//! 系统托盘、右键菜单与全局快捷键 `Ctrl+Shift+H`。
//! 仅在进程内模式且未设置 `AGENT_HUB_NO_TRAY=1` 时初始化；退出时主动释放托盘图标，避免通知区残留。

use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use futures::StreamExt;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::App;
use image::imageops::FilterType;
use muda::{Menu, MenuEvent, MenuItem};
use tongxi_core::core::Core;
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::gpui_shell::GpuiShell;

pub const TRAY_TOOLTIP: &str = "同席 · Agent Hub";
pub const MENU_SHOW_ID: &str = "show";
pub const MENU_QUIT_ID: &str = "quit";

const TRAY_ICON_PNG: &[u8] = include_bytes!("../../src-tauri/icons/icon.png");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowMain,
    Quit,
    ToggleHud,
}

pub struct TrayRuntime {
    tray: Option<TrayIcon>,
    hotkey_manager: Option<GlobalHotKeyManager>,
    hotkey: Option<HotKey>,
}

impl Drop for TrayRuntime {
    fn drop(&mut self) {
        if let (Some(manager), Some(hotkey)) = (self.hotkey_manager.as_ref(), self.hotkey.take()) {
            let _ = manager.unregister(hotkey);
        }
        self.hotkey_manager.take();
        // 主动释放托盘句柄，触发 Shell_NotifyIconW(NIM_DELETE)，不在 Windows 通知区域留僵尸图标。
        self.tray.take();
    }
}

pub fn hud_shortcut() -> HotKey {
    HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyH)
}

pub fn should_enable_tray_and_hotkey(in_process: bool) -> bool {
    let env_val = std::env::var("AGENT_HUB_NO_TRAY").ok();
    should_enable_tray_and_hotkey_from(in_process, env_val.as_deref())
}

pub fn should_enable_tray_and_hotkey_from(in_process: bool, no_tray_env: Option<&str>) -> bool {
    if !in_process {
        return false;
    }
    let Some(val) = no_tray_env.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    !matches!(
        val.to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn menu_action_for_id(id: &str) -> Option<TrayAction> {
    match id {
        MENU_SHOW_ID => Some(TrayAction::ShowMain),
        MENU_QUIT_ID => Some(TrayAction::Quit),
        _ => None,
    }
}

pub fn load_tray_icon() -> Result<Icon, String> {
    let image = image::load_from_memory(TRAY_ICON_PNG)
        .map_err(|e| format!("解码托盘图标失败：{e}"))?;
    let resized = image.resize_exact(32, 32, FilterType::Lanczos3).to_rgba8();
    let (width, height) = resized.dimensions();
    Icon::from_rgba(resized.into_raw(), width, height)
        .map_err(|e| format!("构造托盘图标失败：{e}"))
}

pub fn install(
    in_process: bool,
    core: Arc<Core>,
    shell: Arc<GpuiShell>,
    cx: &mut App,
) -> Option<TrayRuntime> {
    if !should_enable_tray_and_hotkey(in_process) {
        shell.set_hud_shortcut_registered(false);
        return None;
    }

    let (tx, mut rx) = futures::channel::mpsc::unbounded::<TrayAction>();
    let action_core = Arc::clone(&core);
    let action_shell = Arc::clone(&shell);
    cx.spawn(async move |cx| {
        while let Some(action) = rx.next().await {
            match action {
                TrayAction::ShowMain => {
                    let _ = cx.update(|cx| {
                        crate::hud::close_and_focus_main(&action_core, &action_shell, cx);
                    });
                }
                TrayAction::Quit => {
                    action_core.request_quit();
                }
                TrayAction::ToggleHud => {
                    let _ = cx.update(|cx| {
                        crate::hud::toggle_hud(&action_core, &action_shell, cx);
                    });
                }
            }
        }
    })
    .detach();

    let tray = init_tray_icon(&tx);
    let (hotkey_manager, hotkey, registered) = init_global_hotkey(&tx);
    shell.set_hud_shortcut_registered(registered);

    Some(TrayRuntime {
        tray,
        hotkey_manager,
        hotkey,
    })
}

fn init_tray_icon(tx: &UnboundedSender<TrayAction>) -> Option<TrayIcon> {
    let menu = Menu::new();
    let show_item = MenuItem::with_id(MENU_SHOW_ID, "显示主窗口", true, None);
    let quit_item = MenuItem::with_id(MENU_QUIT_ID, "退出", true, None);
    if let Err(err) = menu.append_items(&[&show_item, &quit_item]) {
        crate::log(format!("初始化托盘菜单项失败：{err}"));
        return None;
    }

    let menu_tx = tx.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if let Some(action) = menu_action_for_id(event.id().as_ref()) {
            let _ = menu_tx.unbounded_send(action);
        }
    })));

    let icon = match load_tray_icon() {
        Ok(icon) => icon,
        Err(err) => {
            crate::log(err);
            return None;
        }
    };

    let click_tx = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = click_tx.unbounded_send(TrayAction::ShowMain);
        }
    }));

    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(TRAY_TOOLTIP)
        .with_menu_on_left_click(false)
        .with_icon(icon)
        .build()
    {
        Ok(tray) => Some(tray),
        Err(err) => {
            crate::log(format!("创建系统托盘失败：{err}"));
            None
        }
    }
}

fn init_global_hotkey(
    tx: &UnboundedSender<TrayAction>,
) -> (Option<GlobalHotKeyManager>, Option<HotKey>, bool) {
    let hotkey = hud_shortcut();
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(err) => {
            crate::log(format!("初始化全局快捷键失败：{err}"));
            return (None, None, false);
        }
    };
    if let Err(err) = manager.register(hotkey) {
        crate::log(format!("注册 HUD 快捷键 Ctrl+Shift+H 失败（可能被占用）：{err}"));
        return (Some(manager), None, false);
    }

    let hotkey_id = hotkey.id();
    let hotkey_tx = tx.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.id == hotkey_id && event.state == HotKeyState::Pressed {
            let _ = hotkey_tx.unbounded_send(TrayAction::ToggleHud);
        }
    }));
    (Some(manager), Some(hotkey), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_enable_tray_and_hotkey_respects_mode_and_env() {
        assert!(!should_enable_tray_and_hotkey_from(false, None));
        assert!(!should_enable_tray_and_hotkey_from(false, Some("0")));
        assert!(should_enable_tray_and_hotkey_from(true, None));
        assert!(should_enable_tray_and_hotkey_from(true, Some("")));
        assert!(should_enable_tray_and_hotkey_from(true, Some("0")));
        assert!(should_enable_tray_and_hotkey_from(true, Some("false")));
        assert!(!should_enable_tray_and_hotkey_from(true, Some("1")));
        assert!(!should_enable_tray_and_hotkey_from(true, Some("true")));
        assert!(!should_enable_tray_and_hotkey_from(true, Some(" YES ")));
    }

    #[test]
    fn tray_icon_png_decodes_to_32x32_rgba() {
        assert!(load_tray_icon().is_ok());
    }

    #[test]
    fn hud_shortcut_is_ctrl_shift_h() {
        assert_eq!(
            hud_shortcut(),
            HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyH)
        );
    }

    #[test]
    fn menu_action_maps_show_and_quit() {
        assert_eq!(menu_action_for_id(MENU_SHOW_ID), Some(TrayAction::ShowMain));
        assert_eq!(menu_action_for_id(MENU_QUIT_ID), Some(TrayAction::Quit));
        assert_eq!(menu_action_for_id("unknown"), None);
    }
}
