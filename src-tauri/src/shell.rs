//! 桌面壳层抽象：把退出、快捷键状态、主窗句柄与 HUD 控制从 Core 里剥离出去。

pub trait Shell: Send + Sync + 'static {
    /// 立即退出应用（直接触发壳层退出，不走 request_quit 的交接等待）。
    fn exit(&self, code: i32);

    /// 全局快捷键 Ctrl+Shift+H 当前是否已在系统里注册成功。
    fn hud_shortcut_registered(&self) -> bool {
        false
    }

    /// 主窗口原生句柄（HWND；无主窗或非 Windows 平台返回 0）。
    #[cfg_attr(not(test), allow(dead_code))]
    fn main_window_hwnd(&self) -> isize {
        0
    }

    /// 开关 HUD 窗口并返回实际状态。
    fn set_hud_enabled(&self, _enabled: bool) -> Result<bool, String> {
        Err("当前环境不支持 HUD 窗口".into())
    }

    /// 按逻辑像素设置 HUD 窗口的位置与尺寸。
    fn set_hud_bounds(&self, _x: f64, _y: f64, _w: f64, _h: f64) -> Result<bool, String> {
        Err("当前环境不支持 HUD 窗口".into())
    }
}

/// 测试与无头模式使用的空壳实现。
#[derive(Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct NoopShell;

impl Shell for NoopShell {
    fn exit(&self, _code: i32) {}
}
