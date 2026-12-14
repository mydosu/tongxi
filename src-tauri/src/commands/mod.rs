//! 单一命令表骨架与统一分发入口。
//!
//! 所有前后端命令按子模块拆到 `ENTRIES`，经 `SUB_TABLES` 汇总：
//! - 桌面端（Tauri 过渡薄壳 / 未来 GPUI）与远程网关共用这同一份真源；
//! - 权限（`Read` / `Write` / `DesktopOnly`）、执行模式（`Fast` / `Blocking`）与请求体上限集中声明。

pub mod chat;
pub mod desktop;
pub mod projects;
pub mod runtimes;
pub mod services;

use crate::core::Core;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

pub const MAX_BODY: u64 = 1 << 20;
#[allow(dead_code)] // 供 S4d stage_attachment 与 S4a add_background 使用
pub const MAX_LARGE_BODY: u64 = 48 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Read,
    Write,
    DesktopOnly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExecMode {
    Fast,
    Blocking,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Caller {
    #[cfg_attr(not(test), allow(dead_code))] // S8 GPUI 进程内直连切换前仅单测调用
    Desktop,
    RemoteGateway,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DispatchError {
    Unknown,
    Forbidden,
    BadArgs(String),
    Failed(String),
}

pub struct CommandEntry {
    pub name: &'static str,
    pub access: Access,
    #[cfg_attr(not(test), allow(dead_code))] // S8 GPUI 进程内直连调度前仅单测读取
    pub exec: ExecMode,
    pub max_body: u64,
    pub handler: fn(&Core, Value) -> Result<Value, DispatchError>,
}

/// 各子模块命令表汇总。S4a–S4d 只往各自子模块的 `ENTRIES` 追加，不改此列表。
pub const SUB_TABLES: &[&[CommandEntry]] = &[
    chat::ENTRIES,
    desktop::ENTRIES,
    projects::ENTRIES,
    runtimes::ENTRIES,
    services::ENTRIES,
];

pub fn entries() -> impl Iterator<Item = &'static CommandEntry> {
    SUB_TABLES.iter().flat_map(|table| table.iter())
}

pub fn meta(name: &str) -> Option<&'static CommandEntry> {
    entries().find(|entry| entry.name == name)
}

pub fn dispatch(
    core: &Core,
    caller: Caller,
    name: &str,
    args: Value,
) -> Result<Value, DispatchError> {
    let entry = meta(name).ok_or(DispatchError::Unknown)?;
    if matches!(caller, Caller::RemoteGateway) && matches!(entry.access, Access::DesktopOnly) {
        return Err(DispatchError::Forbidden);
    }
    (entry.handler)(core, args)
}

/// 统一反序列化命令参数；`null` 归一化为 `{}` 以兼容无参 `invoke(cmd)`。
pub fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T, DispatchError> {
    let normalized = if args.is_null() {
        Value::Object(Default::default())
    } else {
        args
    };
    serde_json::from_value(normalized)
        .map_err(|error| DispatchError::BadArgs(format!("参数不合法：{error}")))
}

pub fn to_json<T: Serialize>(result: Result<T, String>) -> Result<Value, DispatchError> {
    let value = result.map_err(DispatchError::Failed)?;
    serde_json::to_value(value).map_err(|error| DispatchError::Failed(error.to_string()))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EmptyArgs {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::shell::NoopShell;
    use serde_json::json;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tongxi-cmd-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn full_table_has_133_unique_entries_and_exact_permissions_and_limits() {
        let mut seen = HashSet::new();
        let mut count = 0usize;
        let (mut read_count, mut write_count, mut desktop_only_count) = (0usize, 0usize, 0usize);
        for entry in entries() {
            assert!(seen.insert(entry.name), "duplicate command {}", entry.name);
            count += 1;
            match entry.access {
                Access::Read => read_count += 1,
                Access::Write => write_count += 1,
                Access::DesktopOnly => desktop_only_count += 1,
            }
            if matches!(entry.name, "stage_attachment" | "add_background") {
                assert_eq!(entry.max_body, MAX_LARGE_BODY, "{} should allow 48 MiB", entry.name);
            } else {
                assert_eq!(entry.max_body, MAX_BODY, "{} should use 1 MiB", entry.name);
            }
        }
        assert_eq!(count, 133);
        assert_eq!(read_count, 33);
        assert_eq!(write_count, 86);
        assert_eq!(desktop_only_count, 14);

        let list_conv = meta("list_conversations").unwrap();
        assert_eq!(list_conv.access, Access::Read);
        assert_eq!(list_conv.exec, ExecMode::Fast);
        assert_eq!(list_conv.max_body, MAX_BODY);

        let hud = meta("set_hud_enabled").unwrap();
        assert_eq!(hud.access, Access::DesktopOnly);
        assert_eq!(hud.exec, ExecMode::Blocking);

        let restart = meta("restart_service").unwrap();
        assert_eq!(restart.access, Access::Write);
        assert_eq!(restart.exec, ExecMode::Blocking);

        assert!(meta("unknown_command_xyz").is_none());
    }

    #[test]
    fn parse_args_handles_null_empty_camel_case_defaults_and_errors() {
        assert!(parse_args::<EmptyArgs>(Value::Null).is_ok());
        assert!(parse_args::<EmptyArgs>(json!({})).is_ok());

        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(rename_all = "camelCase")]
        struct Sample {
            conversation_id: String,
            #[serde(default)]
            cwd: Option<String>,
        }

        let omitted: Sample = parse_args(json!({"conversationId": "c1"})).unwrap();
        assert_eq!(omitted.conversation_id, "c1");
        assert_eq!(omitted.cwd, None);

        let nulled: Sample = parse_args(json!({"conversationId": "c1", "cwd": null})).unwrap();
        assert_eq!(nulled.cwd, None);

        let filled: Sample =
            parse_args(json!({"conversationId": "c1", "cwd": "D:\\repo"})).unwrap();
        assert_eq!(filled.cwd.as_deref(), Some("D:\\repo"));

        let missing = parse_args::<Sample>(json!({})).unwrap_err();
        assert!(matches!(missing, DispatchError::BadArgs(_)));

        let wrong_type = parse_args::<Sample>(json!({"conversationId": 123})).unwrap_err();
        assert!(matches!(wrong_type, DispatchError::BadArgs(_)));
    }

    #[test]
    fn remote_gateway_rejects_desktop_only_and_unknown_commands() {
        let dir = temp_dir("perm");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();

        assert_eq!(
            dispatch(
                &core,
                Caller::RemoteGateway,
                "set_hud_enabled",
                json!({"enabled": true})
            ),
            Err(DispatchError::Forbidden)
        );
        // 桌面调用允许穿过权限校验并落到 NoopShell 返回受控错误。
        assert!(matches!(
            dispatch(
                &core,
                Caller::Desktop,
                "set_hud_enabled",
                json!({"enabled": true})
            ),
            Err(DispatchError::Failed(_))
        ));

        assert_eq!(
            dispatch(&core, Caller::RemoteGateway, "no_such_cmd", json!({})),
            Err(DispatchError::Unknown)
        );
        assert_eq!(
            dispatch(&core, Caller::Desktop, "no_such_cmd", json!({})),
            Err(DispatchError::Unknown)
        );

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dispatch_end_to_end_pilot_commands_on_temp_core() {
        let dir = temp_dir("e2e");
        let events = EventBus::new();
        let sub = events.subscribe();
        let core = Core::boot(dir.clone(), events, Arc::new(NoopShell)).unwrap();

        let info = dispatch(&core, Caller::RemoteGateway, "app_info", Value::Null).unwrap();
        assert_eq!(info["milestone"], 7);
        assert_eq!(info["hud_shortcut"], false);

        let convs = dispatch(
            &core,
            Caller::Desktop,
            "list_conversations",
            json!({"search": "", "archived": false}),
        )
        .unwrap();
        let list = convs.as_array().unwrap();
        assert!(!list.is_empty());
        let direct = list
            .iter()
            .find(|item| item["kind"] == "direct" && item["members"][0] == "codex-win")
            .expect("seeded codex direct conversation");
        let conv_id = direct["id"].as_str().unwrap().to_owned();

        // 省略 Option 字段 cwd 应成功。
        let detail = dispatch(
            &core,
            Caller::RemoteGateway,
            "set_session_cwd",
            json!({"conversationId": conv_id, "agentId": "codex-win"}),
        )
        .unwrap();
        assert_eq!(detail["conversation"]["id"], conv_id);

        let projects = dispatch(&core, Caller::RemoteGateway, "list_projects", Value::Null).unwrap();
        assert_eq!(projects, json!([]));

        let codex = dispatch(&core, Caller::RemoteGateway, "codex_status", json!({})).unwrap();
        assert_eq!(codex["connection"], "disconnected");

        let services =
            dispatch(&core, Caller::Desktop, "service_inventory", json!({})).unwrap();
        assert_eq!(services.as_array().unwrap().len(), 7);

        // 插入一条 pending brain_job，验证 stop_brain_job 经 Core + EventBus 广播 brain-state。
        core.with_store(|store| {
            store
                .connection
                .execute(
                    "INSERT INTO brain_jobs(id,room,seat,chat,kind,content,status,created_at) VALUES('job-1',?1,'codex-win','chat-1','task','hi','pending',1)",
                    [&conv_id],
                )
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .unwrap();
        let stopped = dispatch(
            &core,
            Caller::RemoteGateway,
            "stop_brain_job",
            json!({"conversationId": conv_id, "jobId": "job-1"}),
        )
        .unwrap();
        assert_eq!(stopped, Value::Null);

        let mut saw_brain_state = false;
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        while std::time::Instant::now() < deadline {
            if let Ok(ev) = sub.recv_timeout(Duration::from_millis(100)) {
                if ev.name == "brain-state" {
                    assert_eq!(&*ev.payload, &serde_json::to_string(&conv_id).unwrap());
                    saw_brain_state = true;
                    break;
                }
            }
        }
        assert!(saw_brain_state, "stop_brain_job did not emit brain-state");

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }
}
