//! 桌面壳层、应用信息、主题背景、头像、陪伴、接入扫描、诊断、更新、网关管理命令（S4a 部分归口）。

use super::{
    parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY,
    MAX_LARGE_BODY,
};
use crate::agent_setup::AgentEnv;
use crate::avatars::OwnAvatars;
use crate::backgrounds::Background;
use crate::companion::{CompanionInput, CompanionView};
use crate::core::Core;
use crate::updater::Update;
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
    CommandEntry {
        name: "list_backgrounds",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_list_backgrounds,
    },
    CommandEntry {
        name: "background_image",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_background_image,
    },
    CommandEntry {
        name: "add_background",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_LARGE_BODY,
        handler: dispatch_add_background,
    },
    CommandEntry {
        name: "set_background_mode",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_background_mode,
    },
    CommandEntry {
        name: "set_background_focus",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_background_focus,
    },
    CommandEntry {
        name: "remove_background",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_remove_background,
    },
    CommandEntry {
        name: "own_avatars",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_own_avatars,
    },
    CommandEntry {
        name: "set_own_avatar",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_own_avatar,
    },
    CommandEntry {
        name: "set_agent_avatar",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_agent_avatar,
    },
    CommandEntry {
        name: "companion_config",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_companion_config,
    },
    CommandEntry {
        name: "save_companion",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_save_companion,
    },
    CommandEntry {
        name: "test_companion",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_test_companion,
    },
    CommandEntry {
        name: "scan_agents",
        access: Access::Read,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_scan_agents,
    },
    CommandEntry {
        name: "install_agent",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_install_agent,
    },
    CommandEntry {
        name: "setup_agent",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_setup_agent,
    },
    CommandEntry {
        name: "check_app_update",
        access: Access::Read,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_check_app_update,
    },
    CommandEntry {
        name: "apply_app_update",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_apply_app_update,
    },
    CommandEntry {
        name: "export_diagnostics",
        access: Access::DesktopOnly,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_export_diagnostics,
    },
    CommandEntry {
        name: "pick_folder",
        access: Access::DesktopOnly,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_pick_folder,
    },
    CommandEntry {
        name: "remote_gateway_status",
        access: Access::DesktopOnly,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_remote_gateway_status,
    },
    CommandEntry {
        name: "set_remote_gateway",
        access: Access::DesktopOnly,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_remote_gateway,
    },
    CommandEntry {
        name: "set_remote_gateway_port",
        access: Access::DesktopOnly,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_remote_gateway_port,
    },
    CommandEntry {
        name: "reset_remote_gateway_token",
        access: Access::DesktopOnly,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_reset_remote_gateway_token,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdArgs {
    id: String,
}

pub fn list_backgrounds(core: &Core) -> Result<Vec<Background>, String> {
    core.with_store(|store| store.backgrounds())
}

fn dispatch_list_backgrounds(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(list_backgrounds(core))
}

pub fn background_image(core: &Core, id: &str) -> Result<String, String> {
    core.with_store(|store| {
        store
            .connection
            .query_row("SELECT image FROM backgrounds WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .map_err(|_| "这张背景已被删除".into())
    })
}

fn dispatch_background_image(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: IdArgs = parse_args(args)?;
    to_json(background_image(core, &a.id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddBackgroundArgs {
    name: String,
    mode: String,
    image: String,
    thumb: String,
}

pub fn add_background(
    core: &Core,
    name: &str,
    mode: &str,
    image: &str,
    thumb: &str,
) -> Result<String, String> {
    core.with_store(|store| store.add_background(name, mode, image, thumb))
}

fn dispatch_add_background(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AddBackgroundArgs = parse_args(args)?;
    to_json(add_background(core, &a.name, &a.mode, &a.image, &a.thumb))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetBackgroundModeArgs {
    id: String,
    mode: String,
}

pub fn set_background_mode(core: &Core, id: &str, mode: &str) -> Result<(), String> {
    if !matches!(mode, "cover" | "figure") {
        return Err("显示方式无效".into());
    }
    core.with_store(|store| {
        store
            .connection
            .execute(
                "UPDATE backgrounds SET mode=?1 WHERE id=?2",
                rusqlite::params![mode, id],
            )
            .map(|_| ())
            .map_err(|_| "背景保存失败".into())
    })
}

fn dispatch_set_background_mode(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetBackgroundModeArgs = parse_args(args)?;
    to_json(set_background_mode(core, &a.id, &a.mode))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetBackgroundFocusArgs {
    id: String,
    #[serde(default)]
    focus: Option<f64>,
}

pub fn set_background_focus(core: &Core, id: &str, focus: Option<f64>) -> Result<(), String> {
    if focus.is_some_and(|value| !(0.0..=100.0).contains(&value)) {
        return Err("位置无效".into());
    }
    core.with_store(|store| {
        store
            .connection
            .execute(
                "UPDATE backgrounds SET focus=?1 WHERE id=?2",
                rusqlite::params![focus, id],
            )
            .map(|_| ())
            .map_err(|_| "背景保存失败".into())
    })
}

fn dispatch_set_background_focus(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetBackgroundFocusArgs = parse_args(args)?;
    to_json(set_background_focus(core, &a.id, a.focus))
}

pub fn remove_background(core: &Core, id: &str) -> Result<(), String> {
    core.with_store(|store| {
        store
            .connection
            .execute("DELETE FROM backgrounds WHERE id=?1", [id])
            .map(|_| ())
            .map_err(|_| "背景删除失败".into())
    })
}

fn dispatch_remove_background(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: IdArgs = parse_args(args)?;
    to_json(remove_background(core, &a.id))
}

pub fn own_avatars(core: &Core) -> Result<OwnAvatars, String> {
    core.with_store(|store| store.own_avatars())
}

fn dispatch_own_avatars(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(own_avatars(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetOwnAvatarArgs {
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    avatar: Option<String>,
}

pub fn set_own_avatar(
    core: &Core,
    conversation_id: Option<&str>,
    avatar: Option<&str>,
) -> Result<(), String> {
    core.with_store(|store| store.set_own_avatar(conversation_id, avatar))
}

fn dispatch_set_own_avatar(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetOwnAvatarArgs = parse_args(args)?;
    to_json(set_own_avatar(
        core,
        a.conversation_id.as_deref(),
        a.avatar.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetAgentAvatarArgs {
    agent_id: String,
    #[serde(default)]
    avatar: Option<String>,
}

pub fn set_agent_avatar(core: &Core, agent_id: &str, avatar: Option<&str>) -> Result<(), String> {
    core.with_store(|store| store.set_custom_avatar(agent_id, avatar))
}

fn dispatch_set_agent_avatar(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetAgentAvatarArgs = parse_args(args)?;
    to_json(set_agent_avatar(core, &a.agent_id, a.avatar.as_deref()))
}

pub fn companion_config(core: &Core) -> Result<CompanionView, String> {
    core.with_store(|store| Ok(crate::companion::view(store.companion())))
}

fn dispatch_companion_config(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(companion_config(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompanionArgs {
    config: CompanionInput,
}

pub fn save_companion(core: &Core, config: CompanionInput) -> Result<CompanionView, String> {
    let saved = core.with_store(|store| store.set_companion(config))?;
    // 换了接口就断开，下次连接按新配置来。
    core.albion.stop();
    Ok(crate::companion::view(saved))
}

fn dispatch_save_companion(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: CompanionArgs = parse_args(args)?;
    to_json(save_companion(core, a.config))
}

pub fn test_companion(core: &Core, config: CompanionInput) -> Result<Vec<String>, String> {
    let mut draft = core.with_store(|store| Ok(store.companion()))?;
    draft.configured = true;
    draft.endpoint = config.endpoint;
    draft.key_source = config.key_source;
    draft.key_env = crate::companion::clean(config.key_env);
    draft.key_file = crate::companion::clean(config.key_file);
    draft.key_name = crate::companion::clean(config.key_name);
    if let Some(secret) = config.secret.filter(|secret| !secret.trim().is_empty()) {
        draft.key_secret = Some(crate::companion::protect(secret.trim())?);
    }
    let link = draft.link()?;
    crate::albion_openai::models(&link)
}

fn dispatch_test_companion(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: CompanionArgs = parse_args(args)?;
    to_json(test_companion(core, a.config))
}

pub fn scan_agents(core: &Core) -> Vec<AgentEnv> {
    let data = crate::service_updates::data_directory(core).ok();
    crate::agent_setup::scan(data.as_deref())
}

fn dispatch_scan_agents(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(scan_agents(core)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdArgs {
    agent_id: String,
}

pub fn install_agent(agent_id: &str) -> Result<String, String> {
    crate::agent_setup::install(agent_id)
}

fn dispatch_install_agent(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AgentIdArgs = parse_args(args)?;
    to_json(install_agent(&a.agent_id))
}

pub fn setup_agent(agent_id: &str) -> Result<String, String> {
    crate::agent_setup::setup(agent_id)
}

fn dispatch_setup_agent(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AgentIdArgs = parse_args(args)?;
    to_json(setup_agent(&a.agent_id))
}

pub fn check_app_update() -> Result<Option<Update>, String> {
    crate::updater::check()
}

fn dispatch_check_app_update(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(check_app_update())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyAppUpdateArgs {
    update: Update,
}

pub fn apply_app_update(core: &Core, update: Update) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err("测试版不自我替换，请用正式版更新".into());
    }
    let busy: (i64, i64) = core.with_store(|store| {
        store
            .connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM runs WHERE status IN ('starting','running','cancelling')),(SELECT COUNT(*) FROM brain_jobs WHERE status IN ('pending','running'))",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|error| error.to_string())
    })?;
    if busy != (0, 0) {
        return Err(format!(
            "还有 {} 个回复、{} 件主脑的活没结束，等它们结束再更新",
            busy.0, busy.1
        ));
    }
    let prefix = "https://github.com/mydosu/tongxi/releases/download/";
    if !update.exe_url().starts_with(prefix) || !update.manifest_url().starts_with(prefix) {
        return Err("更新地址不是同席的 GitHub Release".into());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    crate::updater::download_and_swap(&update, &exe)?;
    // 单实例：新版要等本进程退出后再起，不然会被当成第二个实例直接退掉。
    let script = format!(
        "Wait-Process -Id {} -ErrorAction SilentlyContinue; Start-Process -FilePath '{}'",
        std::process::id(),
        exe.to_string_lossy().replace('\'', "''")
    );
    let mut command = std::process::Command::new("powershell.exe");
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &script,
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .map_err(|error| format!("新版已就位，但没能安排重启，请手动重新打开同席：{error}"))?;
    core.shell.exit(0);
    Ok(())
}

fn dispatch_apply_app_update(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ApplyAppUpdateArgs = parse_args(args)?;
    to_json(apply_app_update(core, a.update))
}

pub fn export_diagnostics(core: &Core) -> Result<String, String> {
    crate::diagnostics::export(core)
}

fn dispatch_export_diagnostics(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(export_diagnostics(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickFolderArgs {
    title: String,
    #[serde(default)]
    start: Option<String>,
}

pub fn pick_folder(core: &Core, title: &str, start: Option<&str>) -> Result<Option<String>, String> {
    let owner = core.shell.main_window_hwnd();
    crate::folder_picker::show(owner, title, start)
}

fn dispatch_pick_folder(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: PickFolderArgs = parse_args(args)?;
    to_json(pick_folder(core, &a.title, a.start.as_deref()))
}

pub fn remote_gateway_status(core: &Core) -> Result<crate::remote_gateway::GatewayStatus, String> {
    let gateway = core.gateway.get().ok_or("远程网关尚未初始化")?;
    Ok(gateway.status())
}

fn dispatch_remote_gateway_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(remote_gateway_status(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetRemoteGatewayArgs {
    enabled: bool,
}

pub fn set_remote_gateway(
    core: &Core,
    enabled: bool,
) -> Result<crate::remote_gateway::GatewayStatus, String> {
    let gateway = core.gateway.get().ok_or("远程网关尚未初始化")?;
    gateway.set_enabled(enabled)
}

fn dispatch_set_remote_gateway(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetRemoteGatewayArgs = parse_args(args)?;
    to_json(set_remote_gateway(core, a.enabled))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetRemoteGatewayPortArgs {
    /// null 是自动。
    port: Option<u16>,
}

fn dispatch_set_remote_gateway_port(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetRemoteGatewayPortArgs = parse_args(args)?;
    let gateway = core.gateway.get().ok_or_else(|| DispatchError::Failed("远程网关尚未初始化".into()))?;
    to_json(gateway.set_port(a.port))
}

pub fn reset_remote_gateway_token(
    core: &Core,
) -> Result<crate::remote_gateway::GatewayStatus, String> {
    let gateway = core.gateway.get().ok_or("远程网关尚未初始化")?;
    gateway.reset_token()
}

fn dispatch_reset_remote_gateway_token(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(reset_remote_gateway_token(core))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{dispatch, meta, Caller};
    use crate::events::EventBus;
    use crate::shell::NoopShell;
    use serde_json::json;
    use std::collections::HashSet;
    use std::sync::Arc;

    #[test]
    fn desktop_entries_count_limits_permissions_and_exec_modes_match() {
        let mut seen = HashSet::new();
        for entry in ENTRIES {
            assert!(seen.insert(entry.name), "duplicate command {}", entry.name);
            let expected_limit = if entry.name == "add_background" {
                MAX_LARGE_BODY
            } else {
                MAX_BODY
            };
            assert_eq!(entry.max_body, expected_limit, "{}", entry.name);
        }
        assert_eq!(ENTRIES.len(), 25);
        assert_eq!(
            meta("add_background").unwrap().max_body,
            MAX_LARGE_BODY
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.access == Access::Read)
                .count(),
            7
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.access == Access::Write)
                .count(),
            11
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.access == Access::DesktopOnly)
                .count(),
            7
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.exec == ExecMode::Blocking)
                .count(),
            7
        );
    }

    #[test]
    fn desktop_args_deserialize_camel_case_and_defaults() {
        let focus_omitted: SetBackgroundFocusArgs = parse_args(json!({"id": "bg1"})).unwrap();
        assert_eq!(focus_omitted.id, "bg1");
        assert_eq!(focus_omitted.focus, None);

        let focus_set: SetBackgroundFocusArgs =
            parse_args(json!({"id": "bg1", "focus": 42.5})).unwrap();
        assert_eq!(focus_set.focus, Some(42.5));

        let own: SetOwnAvatarArgs = parse_args(Value::Null).unwrap();
        assert_eq!(own.conversation_id, None);
        assert_eq!(own.avatar, None);

        let agent_avatar: SetAgentAvatarArgs =
            parse_args(json!({"agentId": "codex-win"})).unwrap();
        assert_eq!(agent_avatar.agent_id, "codex-win");
        assert_eq!(agent_avatar.avatar, None);

        let comp: CompanionArgs = parse_args(json!({
            "config": {
                "name": "小夜",
                "endpoint": "http://127.0.0.1:11434",
                "keySource": "none"
            }
        }))
        .unwrap();
        assert_eq!(comp.config.name, "小夜");
        assert_eq!(comp.config.secret, None);

        let folder: PickFolderArgs = parse_args(json!({"title": "选目录"})).unwrap();
        assert_eq!(folder.title, "选目录");
        assert_eq!(folder.start, None);

        let agent_id: AgentIdArgs = parse_args(json!({"agentId": "claude-win"})).unwrap();
        assert_eq!(agent_id.agent_id, "claude-win");
    }

    #[test]
    fn desktop_only_and_gateway_placeholders_respect_caller() {
        let dir = std::env::temp_dir().join(format!("tongxi-desk-cmd-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();

        for cmd in [
            "export_diagnostics",
            "pick_folder",
            "remote_gateway_status",
            "set_remote_gateway",
            "reset_remote_gateway_token",
        ] {
            assert_eq!(
                dispatch(&core, Caller::RemoteGateway, cmd, json!({})),
                Err(DispatchError::Forbidden),
                "{cmd} should be forbidden on RemoteGateway"
            );
        }

        for cmd in [
            "remote_gateway_status",
            "reset_remote_gateway_token",
        ] {
            match dispatch(&core, Caller::Desktop, cmd, Value::Null) {
                Err(DispatchError::Failed(msg)) => assert!(msg.contains("尚未初始化"), "{cmd}: {msg}"),
                other => panic!("unexpected result for {cmd}: {other:?}"),
            }
        }
        assert!(matches!(
            dispatch(&core, Caller::Desktop, "set_remote_gateway", json!({"enabled": false})),
            Err(DispatchError::Failed(_))
        ));

        crate::remote_gateway::init(&core, crate::web_assets::EmptyAssets::new()).unwrap();

        let status = dispatch(&core, Caller::Desktop, "remote_gateway_status", Value::Null).unwrap();
        assert_eq!(status["enabled"], false);
        assert_eq!(status["running"], false);

        let toggled = dispatch(
            &core,
            Caller::Desktop,
            "set_remote_gateway",
            json!({"enabled": false}),
        )
        .unwrap();
        assert_eq!(toggled["enabled"], false);

        let set_port = |port: Value| dispatch(&core, Caller::Desktop, "set_remote_gateway_port", json!({ "port": port }));
        assert_eq!(set_port(json!(23456)).unwrap()["port"], 23456);
        assert!(set_port(json!(0)).is_err());
        assert_eq!(set_port(Value::Null).unwrap()["port"], Value::Null);

        let reset = dispatch(
            &core,
            Caller::Desktop,
            "reset_remote_gateway_token",
            Value::Null,
        )
        .unwrap();
        assert_eq!(reset["enabled"], false);

        let bg_id = dispatch(
            &core,
            Caller::RemoteGateway,
            "add_background",
            json!({
                "name": "窗边",
                "mode": "cover",
                "image": "data:image/webp;base64,AAAA",
                "thumb": "data:image/webp;base64,AA"
            }),
        )
        .unwrap();
        let bg_id = bg_id.as_str().unwrap().to_owned();
        assert_eq!(
            dispatch(
                &core,
                Caller::RemoteGateway,
                "background_image",
                json!({"id": bg_id})
            )
            .unwrap(),
            json!("data:image/webp;base64,AAAA")
        );
        dispatch(
            &core,
            Caller::RemoteGateway,
            "set_background_focus",
            json!({"id": bg_id, "focus": 25.0}),
        )
        .unwrap();
        dispatch(
            &core,
            Caller::RemoteGateway,
            "remove_background",
            json!({"id": bg_id}),
        )
        .unwrap();

        dispatch(
            &core,
            Caller::RemoteGateway,
            "set_own_avatar",
            json!({"avatar": "color:#5fae86"}),
        )
        .unwrap();
        let own = dispatch(&core, Caller::RemoteGateway, "own_avatars", Value::Null).unwrap();
        assert_eq!(own["user"], "color:#5fae86");

        let comp = dispatch(&core, Caller::RemoteGateway, "companion_config", Value::Null).unwrap();
        assert!(comp.get("has_secret").is_some());

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }
}
