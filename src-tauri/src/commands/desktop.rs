//! 桌面壳层、应用信息、主题背景、头像、诊断、更新、网关管理命令（S4a 部分归口）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY};
use crate::core::Core;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ENTRIES: &[CommandEntry] = &[
    CommandEntry {
        name: "app_info",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_app_info,
    },
    CommandEntry {
        name: "set_hud_enabled",
        access: Access::DesktopOnly,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_set_hud_enabled,
    },
];

#[derive(Serialize)]
pub struct AppInfo {
    pub version: String,
    pub milestone: u32,
    pub database_path: String,
    /// Ctrl+Shift+H 是否真的在系统里注册成功（问壳层，不问自己）。
    pub hud_shortcut: bool,
    /// 启动时是否自动扫描并接入本机成员；`AGENT_HUB_AUTOCONNECT=0` 关掉（自动化测试用）。
    pub autoconnect: bool,
}

pub fn app_info(core: &Core) -> Result<AppInfo, String> {
    core.with_store(|store| {
        Ok(AppInfo {
            version: env!("CARGO_PKG_VERSION").into(),
            milestone: 7,
            database_path: store.path.to_string_lossy().into(),
            hud_shortcut: core.shell.hud_shortcut_registered(),
            autoconnect: std::env::var("AGENT_HUB_AUTOCONNECT").map_or(true, |value| value != "0"),
        })
    })
}

fn dispatch_app_info(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(app_info(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHudEnabledArgs {
    enabled: bool,
}

pub fn set_hud_enabled(core: &Core, enabled: bool) -> Result<bool, String> {
    core.shell.set_hud_enabled(enabled)
}

fn dispatch_set_hud_enabled(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetHudEnabledArgs = parse_args(args)?;
    to_json(set_hud_enabled(core, a.enabled))
}
