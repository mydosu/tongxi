//! GPUI 桌面壳层：实现 `tongxi_core::shell::Shell`、数据目录解析、按目录隔离的 Win32 单实例锁与唤起管道。

use std::cell::Cell;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;

use futures::{channel::mpsc::UnboundedSender, StreamExt};
use gpui_kit::{AnyWindowHandle, App, AppContext};
use sha2::{Digest, Sha256};
use tongxi_core::core::Core;
use tongxi_core::shell::Shell;

const APP_IDENTIFIER: &str = "local.personal.agenthub";

#[derive(Default)]
struct HudHooks {
    set_enabled: Option<Box<dyn Fn(bool) -> Result<bool, String> + Send + Sync>>,
    set_bounds: Option<Box<dyn Fn(f64, f64, f64, f64) -> Result<bool, String> + Send + Sync>>,
}

#[derive(Clone, Copy)]
enum ShellCommand {
    Quit,
    FocusMain,
}

pub struct GpuiShell {
    core: Mutex<Option<Weak<Core>>>,
    hwnd: AtomicIsize,
    exiting: AtomicBool,
    exit_code: AtomicI32,
    hud_shortcut_registered: AtomicBool,
    hud_hooks: Mutex<HudHooks>,
    ui_tx: Mutex<Option<UnboundedSender<ShellCommand>>>,
    instance_lock: Mutex<Option<InstanceLock>>,
    exit_hook: Mutex<Option<Box<dyn Fn(i32) + Send + Sync>>>,
}

impl GpuiShell {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            core: Mutex::new(None),
            hwnd: AtomicIsize::new(0),
            exiting: AtomicBool::new(false),
            exit_code: AtomicI32::new(0),
            hud_shortcut_registered: AtomicBool::new(false),
            hud_hooks: Mutex::new(HudHooks::default()),
            ui_tx: Mutex::new(None),
            instance_lock: Mutex::new(None),
            exit_hook: Mutex::new(None),
        })
    }

    pub fn attach_core(&self, core: &Arc<Core>) {
        *self.core.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(core));
    }

    pub fn set_main_hwnd(&self, hwnd: isize) {
        self.hwnd.store(hwnd, Ordering::SeqCst);
    }

    /// 在 GPUI 主线程安装后台->前台控制通道（退出与前置激活主窗口）。
    pub fn install_ui_channel(&self, cx: &mut App) -> Rc<Cell<Option<AnyWindowHandle>>> {
        let main_window = Rc::new(Cell::new(None));
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<ShellCommand>();
        *self.ui_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let win_cell = main_window.clone();
        cx.spawn(async move |cx| {
            while let Some(cmd) = rx.next().await {
                match cmd {
                    ShellCommand::Quit => {
                        cx.update(|cx| cx.quit());
                    }
                    ShellCommand::FocusMain => {
                        if let Some(handle) = win_cell.get() {
                            let _ = cx.update_window(handle, |_, window, _| {
                                window.activate_window();
                            });
                        }
                    }
                }
            }
        })
        .detach();
        main_window
    }

    pub fn set_hud_shortcut_registered(&self, registered: bool) {
        self.hud_shortcut_registered.store(registered, Ordering::SeqCst);
    }

    pub fn set_hud_hooks(
        &self,
        set_enabled: impl Fn(bool) -> Result<bool, String> + Send + Sync + 'static,
        set_bounds: impl Fn(f64, f64, f64, f64) -> Result<bool, String> + Send + Sync + 'static,
    ) {
        let mut hooks = self.hud_hooks.lock().unwrap_or_else(|e| e.into_inner());
        hooks.set_enabled = Some(Box::new(set_enabled));
        hooks.set_bounds = Some(Box::new(set_bounds));
    }

    pub fn set_instance_lock(&self, lock: InstanceLock) {
        *self.instance_lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(lock);
    }

    pub fn release_instance_lock(&self) {
        let lock = self.instance_lock.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(lock);
    }

    pub fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::SeqCst)
    }

    pub fn exit_code(&self) -> i32 {
        self.exit_code.load(Ordering::SeqCst)
    }

    /// 把主窗口从最小化或后台唤回前台（单实例二次拉起时经管道调用）。
    pub fn focus_main_window(&self) {
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        #[cfg(windows)]
        if hwnd != 0 {
            focus_hwnd(hwnd);
        }
        if let Some(tx) = self.ui_tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.unbounded_send(ShellCommand::FocusMain);
        }
    }

    /// 打开 HUD 时收起主窗口（保留状态不销毁，关 HUD 时再唤回）。
    pub fn hide_main_window(&self) {
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        #[cfg(windows)]
        if hwnd != 0 {
            hide_hwnd(hwnd);
        }
    }

    /// 主窗口这会儿是不是摆在桌面上（没被收进托盘）。
    pub fn main_window_visible(&self) -> bool {
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        #[cfg(windows)]
        if hwnd != 0 {
            return unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd as *mut _) != 0 };
        }
        hwnd != 0
    }

    #[cfg(test)]
    fn set_exit_hook(&self, hook: impl Fn(i32) + Send + Sync + 'static) {
        *self.exit_hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(hook));
    }
}

impl Shell for GpuiShell {
    /// 直接关闭核心并释放单实例互斥量后退出，绝不回绕 `request_quit()`，免得自更新等路径卡住。
    fn exit(&self, code: i32) {
        self.exit_code.store(code, Ordering::SeqCst);
        self.exiting.store(true, Ordering::SeqCst);

        let core = self.core.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
        if let Some(core) = core {
            core.shutdown();
        }
        self.release_instance_lock();

        if let Some(hook) = self.exit_hook.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            hook(code);
            return;
        }

        let sent = self
            .ui_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|tx| tx.unbounded_send(ShellCommand::Quit).is_ok());
        if !sent {
            std::process::exit(code);
        }
    }

    fn hud_shortcut_registered(&self) -> bool {
        self.hud_shortcut_registered.load(Ordering::SeqCst)
    }

    fn main_window_hwnd(&self) -> isize {
        self.hwnd.load(Ordering::SeqCst)
    }

    fn set_hud_enabled(&self, enabled: bool) -> Result<bool, String> {
        let hooks = self.hud_hooks.lock().unwrap_or_else(|e| e.into_inner());
        match &hooks.set_enabled {
            Some(handler) => handler(enabled),
            None => Err("HUD 窗口将在后续桌面壳接入步骤提供".into()),
        }
    }

    fn set_hud_bounds(&self, x: f64, y: f64, width: f64, height: f64) -> Result<bool, String> {
        let hooks = self.hud_hooks.lock().unwrap_or_else(|e| e.into_inner());
        match &hooks.set_bounds {
            Some(handler) => handler(x, y, width, height),
            None => Err("HUD 窗口将在后续桌面壳接入步骤提供".into()),
        }
    }
}

/// 解析进程内模式的数据目录：`--data-dir` > `AGENT_HUB_DATA_DIR`（须绝对路径）> `%LOCALAPPDATA%\local.personal.agenthub`。
pub fn resolve_data_dir(cli_data_dir: Option<&Path>) -> Result<PathBuf, String> {
    let env_dir = std::env::var_os("AGENT_HUB_DATA_DIR");
    let local_app_data = std::env::var_os("LOCALAPPDATA");
    resolve_data_dir_from(cli_data_dir, env_dir.as_deref(), local_app_data.as_deref())
}

pub fn resolve_data_dir_from(
    cli_data_dir: Option<&Path>,
    env_data_dir: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Result<PathBuf, String> {
    if let Some(dir) = cli_data_dir {
        if dir.as_os_str().is_empty() {
            return Err("--data-dir 不能为空".into());
        }
        if !dir.is_absolute() {
            return Err("--data-dir 必须是绝对路径".into());
        }
        return Ok(dir.to_path_buf());
    }
    if let Some(value) = env_data_dir.filter(|v| !v.is_empty()) {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err("AGENT_HUB_DATA_DIR 必须是绝对路径".into());
        }
        return Ok(path);
    }
    let base = local_app_data
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(fallback_local_app_data)
        .ok_or_else(|| "无法解析 LOCALAPPDATA 数据目录".to_string())?;
    Ok(base.join(APP_IDENTIFIER))
}

fn fallback_local_app_data() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join("AppData").join("Local"))
}

fn normalize_path_for_hash(dir: &Path) -> String {
    let mut text = dir.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = text.strip_prefix(r"\\?\") {
        text = stripped.to_string();
    }
    while text.ends_with('\\') && !(text.len() == 3 && text.as_bytes()[1] == b':') {
        text.pop();
    }
    text.to_lowercase()
}

/// 数据目录 SHA-256 前 16 位十六进制，用于隔离正式版与测试版的互斥量和管道名。
pub fn data_dir_hash(dir: &Path) -> String {
    let normalized = normalize_path_for_hash(dir);
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub fn mutex_name(dir: &Path) -> String {
    format!("Local\\TongxiAgentHub_{}", data_dir_hash(dir))
}

pub fn pipe_name(dir: &Path) -> String {
    format!(r"\\.\pipe\TongxiAgentHub_{}", data_dir_hash(dir))
}

pub enum InstanceAcquire {
    Primary(InstanceLock),
    SecondarySignaled,
}

pub struct InstanceLock {
    #[cfg(windows)]
    mutex_handle: isize,
    pipe: String,
    stop: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

impl InstanceLock {
    /// 启动轻量命名管道监听线程：副实例发来 `"focus"` 时触发 `on_focus`，随 `shutdown` 或析构退出。
    pub fn start_focus_listener(
        &mut self,
        shutdown: Arc<AtomicBool>,
        on_focus: impl Fn() + Send + Sync + 'static,
    ) {
        if self.listener.is_some() {
            return;
        }
        #[cfg(windows)]
        {
            let pipe = self.pipe.clone();
            let stop = Arc::clone(&self.stop);
            self.listener = Some(std::thread::spawn(move || {
                run_pipe_listener(&pipe, &shutdown, &stop, &on_focus);
            }));
        }
        #[cfg(not(windows))]
        {
            let _ = (shutdown, on_focus);
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.listener.take() {
            let _ = handle.join();
        }
        #[cfg(windows)]
        if self.mutex_handle != 0 {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.mutex_handle as *mut _);
            }
            self.mutex_handle = 0;
        }
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn focus_hwnd(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindow, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    unsafe {
        let hwnd = hwnd as *mut _;
        if IsWindow(hwnd) == 0 {
            return;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        SetForegroundWindow(hwnd);
    }
}

/// 把整个进程的工作集还给系统：任务管理器里的内存从几十 MB 掉到个位数；页留在系统的备用列表里，
/// 再用到时按需换回（不读盘），所以只在界面收起来以后做。
pub fn trim_working_set() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(windows)]
fn hide_hwnd(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, ShowWindow, SW_HIDE};
    unsafe {
        let hwnd = hwnd as *mut _;
        if IsWindow(hwnd) != 0 {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(windows)]
pub fn acquire_single_instance(dir: &Path) -> Result<InstanceAcquire, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let mutex = mutex_name(dir);
    let pipe = pipe_name(dir);
    let mutex_w = wide(&mutex);
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_w.as_ptr()) };
    if handle.is_null() {
        return Err(format!("创建单实例互斥量失败：{}", unsafe { GetLastError() }));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        signal_existing_instance(&pipe);
        return Ok(InstanceAcquire::SecondarySignaled);
    }
    Ok(InstanceAcquire::Primary(InstanceLock {
        mutex_handle: handle as isize,
        pipe,
        stop: Arc::new(AtomicBool::new(false)),
        listener: None,
    }))
}

#[cfg(not(windows))]
pub fn acquire_single_instance(dir: &Path) -> Result<InstanceAcquire, String> {
    Ok(InstanceAcquire::Primary(InstanceLock {
        pipe: pipe_name(dir),
        stop: Arc::new(AtomicBool::new(false)),
        listener: None,
    }))
}

#[cfg(windows)]
fn signal_existing_instance(pipe: &str) {
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, WriteFile, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

    let pipe_w = wide(pipe);
    unsafe {
        let _ = WaitNamedPipeW(pipe_w.as_ptr(), 1500);
        let handle = CreateFileW(
            pipe_w.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return;
        }
        let mut written = 0u32;
        let payload = b"focus";
        let _ = WriteFile(
            handle,
            payload.as_ptr(),
            payload.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        );
        CloseHandle(handle);
    }
}

#[cfg(windows)]
fn run_pipe_listener(
    pipe: &str,
    shutdown: &AtomicBool,
    stop: &AtomicBool,
    on_focus: &(dyn Fn() + Send + Sync),
) {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        ReadFile, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
    use windows_sys::Win32::System::IO::{CancelIo, OVERLAPPED};

    let pipe_w = wide(pipe);
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return;
    }

    while !shutdown.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
        unsafe {
            let _ = ResetEvent(event);
        }
        let handle = unsafe {
            CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                0,
                128,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        }

        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event;
        let connected = unsafe { ConnectNamedPipe(handle, &mut overlapped) };
        let ready = if connected != 0 {
            true
        } else {
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                true
            } else if err == ERROR_IO_PENDING {
                loop {
                    if shutdown.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst) {
                        unsafe {
                            let _ = CancelIo(handle);
                        }
                        break false;
                    }
                    let wait = unsafe { WaitForSingleObject(event, 100) };
                    if wait == WAIT_OBJECT_0 {
                        break true;
                    }
                    if wait != WAIT_TIMEOUT {
                        unsafe {
                            let _ = CancelIo(handle);
                        }
                        break false;
                    }
                }
            } else {
                false
            }
        };

        if ready && !shutdown.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
            let mut buf = [0u8; 64];
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 && buf[..read as usize].starts_with(b"focus") {
                on_focus();
            }
        }

        unsafe {
            let _ = DisconnectNamedPipe(handle);
            CloseHandle(handle);
        }
    }

    unsafe {
        CloseHandle(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};
    use tongxi_core::events::EventBus;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tongxi-gpui-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_data_dir_prefers_cli_then_env_then_local_app_data() {
        let cli = PathBuf::from(r"D:\custom\cli-dir");
        let env = OsStr::new(r"D:\custom\env-dir");
        let local = OsStr::new(r"C:\Users\demo\AppData\Local");

        assert_eq!(
            resolve_data_dir_from(Some(&cli), Some(env), Some(local)).unwrap(),
            cli
        );
        assert_eq!(
            resolve_data_dir_from(None, Some(env), Some(local)).unwrap(),
            PathBuf::from(r"D:\custom\env-dir")
        );
        assert_eq!(
            resolve_data_dir_from(None, None, Some(local)).unwrap(),
            PathBuf::from(r"C:\Users\demo\AppData\Local").join("local.personal.agenthub")
        );
        assert!(resolve_data_dir_from(Some(Path::new("relative")), None, Some(local)).is_err());
        assert!(resolve_data_dir_from(None, Some(OsStr::new("relative")), Some(local)).is_err());
    }

    #[test]
    fn data_dir_mutex_and_pipe_names_distinguish_prod_and_test_dirs() {
        let prod = Path::new(r"C:\Users\24346\AppData\Local\local.personal.agenthub");
        let prod_slash = Path::new(r"\\?\C:\Users\24346\AppData\Local\local.personal.agenthub\");
        let test = Path::new(r"D:\AI\tongxi\_tmp\test-hub");

        assert_eq!(mutex_name(prod), mutex_name(prod_slash));
        assert_ne!(mutex_name(prod), mutex_name(test));
        assert!(mutex_name(prod).starts_with("Local\\TongxiAgentHub_"));
        assert_eq!(mutex_name(prod).len(), "Local\\TongxiAgentHub_".len() + 16);
        assert!(pipe_name(test).starts_with(r"\\.\pipe\TongxiAgentHub_"));
        assert_ne!(pipe_name(prod), pipe_name(test));
    }

    #[test]
    fn single_instance_lock_signals_focus_and_releases_on_drop() {
        let dir = temp_dir("mutex");
        let shutdown = Arc::new(AtomicBool::new(false));
        let focuses = Arc::new(AtomicUsize::new(0));

        let mut primary = match acquire_single_instance(&dir).unwrap() {
            InstanceAcquire::Primary(lock) => lock,
            InstanceAcquire::SecondarySignaled => panic!("expected primary lock"),
        };
        let focuses_cb = Arc::clone(&focuses);
        primary.start_focus_listener(Arc::clone(&shutdown), move || {
            focuses_cb.fetch_add(1, Ordering::SeqCst);
        });

        // 稍微等命名管道开始接收连接。
        std::thread::sleep(Duration::from_millis(40));
        match acquire_single_instance(&dir).unwrap() {
            InstanceAcquire::SecondarySignaled => {}
            InstanceAcquire::Primary(_) => panic!("expected secondary instance to detect mutex"),
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        while focuses.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(focuses.load(Ordering::SeqCst), 1);

        shutdown.store(true, Ordering::SeqCst);
        drop(primary);

        // 释放后同一个目录应能再次以主实例加锁。
        let next = acquire_single_instance(&dir).unwrap();
        assert!(matches!(next, InstanceAcquire::Primary(_)));
        drop(next);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shell_exit_shuts_down_core_directly_without_wrapping_request_quit() {
        let dir = temp_dir("shell-exit");
        let shell = GpuiShell::new();
        let hook_code = Arc::new(AtomicI32::new(-1));
        let hook_code_cb = Arc::clone(&hook_code);
        shell.set_exit_hook(move |code| {
            hook_code_cb.store(code, Ordering::SeqCst);
        });

        let lock = match acquire_single_instance(&dir).unwrap() {
            InstanceAcquire::Primary(lock) => lock,
            InstanceAcquire::SecondarySignaled => panic!("expected primary lock"),
        };
        shell.set_instance_lock(lock);

        let core = Core::boot(dir.clone(), EventBus::new(), shell.clone()).unwrap();
        shell.attach_core(&core);

        shell.exit(7);

        assert!(shell.is_exiting());
        assert_eq!(hook_code.load(Ordering::SeqCst), 7);
        assert!(core.shutdown.load(Ordering::SeqCst));
        // 若走了 request_quit，再次触发会被视为二次强退或曾发出 brain-wrap-up；这里验证锁已放开。
        let reacquired = acquire_single_instance(&dir).unwrap();
        assert!(matches!(reacquired, InstanceAcquire::Primary(_)));
        drop(reacquired);

        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }
}
