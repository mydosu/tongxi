//! 项目管理、席位与群聊讨论相关命令（S4a 主阵地）。

use super::{
    parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY,
};
use crate::core::Core;
use crate::group_store::Discussion;
use crate::project_sessions::{BindingChoice, SessionBinding};
use crate::project_store::{Project, RoleChoice};
use crate::store::ConversationDetail;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

pub const ENTRIES: &[CommandEntry] = &[
    CommandEntry {
        name: "list_projects",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_list_projects,
    },
    CommandEntry {
        name: "register_project",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_register_project,
    },
    CommandEntry {
        name: "bind_project",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_bind_project,
    },
    CommandEntry {
        name: "release_project",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_release_project,
    },
    CommandEntry {
        name: "set_project_summary",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_project_summary,
    },
    CommandEntry {
        name: "set_project_coordinator",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_project_coordinator,
    },
    CommandEntry {
        name: "set_project_permission",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_project_permission,
    },
    CommandEntry {
        name: "set_project_accept",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_project_accept,
    },
    CommandEntry {
        name: "set_project_spend_cap",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_project_spend_cap,
    },
    CommandEntry {
        name: "set_project_grants",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_project_grants,
    },
    CommandEntry {
        name: "project_session_bindings",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_project_session_bindings,
    },
    CommandEntry {
        name: "add_project_seat",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_add_project_seat,
    },
    CommandEntry {
        name: "remove_project_seat",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_remove_project_seat,
    },
    CommandEntry {
        name: "leader_name",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_leader_name,
    },
    CommandEntry {
        name: "rename_agent",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_rename_agent,
    },
    CommandEntry {
        name: "rename_project_seat",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_rename_project_seat,
    },
    CommandEntry {
        name: "bind_project_sessions",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_bind_project_sessions,
    },
    CommandEntry {
        name: "discussion_status",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_discussion_status,
    },
    CommandEntry {
        name: "start_discussion",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_start_discussion,
    },
    CommandEntry {
        name: "cancel_discussion",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_cancel_discussion,
    },
];

pub fn list_projects(core: &Core) -> Result<Vec<Project>, String> {
    core.with_store(|store| store.projects())
}

fn dispatch_list_projects(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(list_projects(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterProjectArgs {
    name: String,
    root: String,
}

pub fn register_project(core: &Core, name: &str, root: &str) -> Result<Project, String> {
    let root = crate::project_worktree::project_root(Path::new(root))?;
    core.with_store(|store| store.register_project(name, &root.to_string_lossy()))
}

fn dispatch_register_project(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RegisterProjectArgs = parse_args(args)?;
    to_json(register_project(core, &a.name, &a.root))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BindProjectArgs {
    conversation_id: String,
    #[serde(default)]
    project_id: Option<String>,
}

pub fn bind_project(
    core: &Core,
    conversation_id: &str,
    project_id: Option<&str>,
) -> Result<(), String> {
    if let Some(project_id) = project_id {
        let root = core.with_store(|store| {
            if store.conversation(conversation_id)?.kind != "group" {
                return Err("只有群聊才能绑定项目".into());
            }
            store.guard_discussion(conversation_id)?;
            Ok(store.project(project_id)?.root)
        })?;
        crate::project_worktree::initialize_safe_repository(Path::new(&root))?;
    }
    core.with_store(|store| {
        store.bind_project(conversation_id, project_id)?;
        store.ensure_project_agent_chats(conversation_id).map(|_| ())
    })
}

fn dispatch_bind_project(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: BindProjectArgs = parse_args(args)?;
    to_json(bind_project(
        core,
        &a.conversation_id,
        a.project_id.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectIdArgs {
    project_id: String,
}

pub fn release_project(core: &Core, project_id: &str) -> Result<Vec<Project>, String> {
    core.with_store(|store| {
        store.release_project(project_id)?;
        store.projects()
    })
}

fn dispatch_release_project(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ProjectIdArgs = parse_args(args)?;
    to_json(release_project(core, &a.project_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectSummaryArgs {
    project_id: String,
    enabled: bool,
}

pub fn set_project_summary(
    core: &Core,
    project_id: &str,
    enabled: bool,
) -> Result<Project, String> {
    core.with_store(|store| store.set_project_summary(project_id, enabled))
}

fn dispatch_set_project_summary(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetProjectSummaryArgs = parse_args(args)?;
    to_json(set_project_summary(core, &a.project_id, a.enabled))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectCoordinatorArgs {
    conversation_id: String,
    coordinator: RoleChoice,
}

pub fn set_project_coordinator(
    core: &Core,
    conversation_id: &str,
    coordinator: &RoleChoice,
) -> Result<ConversationDetail, String> {
    if let Ok(snapshot) = core.native_snapshot(&coordinator.agent) {
        if snapshot.connection == "connected" {
            crate::models::validate_selection(
                &snapshot.models,
                coordinator.model.as_deref(),
                coordinator.effort.as_deref(),
                snapshot.default_model.as_deref(),
            )?;
        }
    }
    core.with_store(|store| {
        store.set_project_coordinator(conversation_id, coordinator)?;
        // 换了主脑成员就建好它的主脑会话，模型和思考强度同步过去。
        store.ensure_project_agent_chats(conversation_id)?;
        store.detail(conversation_id)
    })
}

fn dispatch_set_project_coordinator(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetProjectCoordinatorArgs = parse_args(args)?;
    to_json(set_project_coordinator(
        core,
        &a.conversation_id,
        &a.coordinator,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectPermissionArgs {
    conversation_id: String,
    tier: String,
}

pub fn set_project_permission(
    core: &Core,
    conversation_id: &str,
    tier: &str,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.set_permission_tier(conversation_id, tier)?;
        store.detail(conversation_id)
    })
}

fn dispatch_set_project_permission(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetProjectPermissionArgs = parse_args(args)?;
    to_json(set_project_permission(core, &a.conversation_id, &a.tier))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectAcceptArgs {
    conversation_id: String,
    mode: String,
}

pub fn set_project_accept(
    core: &Core,
    conversation_id: &str,
    mode: &str,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        if store.conversation_project(conversation_id)?.is_none() {
            return Err("请先绑定项目".into());
        }
        crate::project_requests::set_accept_mode(&store.connection, conversation_id, mode)?;
        store.detail(conversation_id)
    })
}

fn dispatch_set_project_accept(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetProjectAcceptArgs = parse_args(args)?;
    to_json(set_project_accept(core, &a.conversation_id, &a.mode))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectSpendCapArgs {
    conversation_id: String,
    caps: BTreeMap<String, f64>,
}

pub fn set_project_spend_cap(
    core: &Core,
    conversation_id: &str,
    caps: BTreeMap<String, f64>,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.set_spend_cap(conversation_id, caps)?;
        store.detail(conversation_id)
    })
}

fn dispatch_set_project_spend_cap(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetProjectSpendCapArgs = parse_args(args)?;
    to_json(set_project_spend_cap(core, &a.conversation_id, a.caps))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetProjectGrantsArgs {
    conversation_id: String,
    grants: String,
}

pub fn set_project_grants(
    core: &Core,
    conversation_id: &str,
    grants: &str,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.set_project_grants(conversation_id, grants)?;
        store.detail(conversation_id)
    })
}

fn dispatch_set_project_grants(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetProjectGrantsArgs = parse_args(args)?;
    to_json(set_project_grants(core, &a.conversation_id, &a.grants))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdArgs {
    conversation_id: String,
}

pub fn project_session_bindings(
    core: &Core,
    conversation_id: &str,
) -> Result<Vec<SessionBinding>, String> {
    core.with_store(|store| store.project_session_bindings(conversation_id))
}

fn dispatch_project_session_bindings(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(project_session_bindings(core, &a.conversation_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddProjectSeatArgs {
    conversation_id: String,
    agent_id: String,
    #[serde(default)]
    label: Option<String>,
}

pub fn add_project_seat(
    core: &Core,
    conversation_id: &str,
    agent_id: &str,
    label: Option<&str>,
) -> Result<String, String> {
    core.with_store(|store| store.add_project_seat(conversation_id, agent_id, label))
}

fn dispatch_add_project_seat(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AddProjectSeatArgs = parse_args(args)?;
    to_json(add_project_seat(
        core,
        &a.conversation_id,
        &a.agent_id,
        a.label.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveProjectSeatArgs {
    conversation_id: String,
    seat_id: String,
}

pub fn remove_project_seat(
    core: &Core,
    conversation_id: &str,
    seat_id: &str,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.remove_project_seat(conversation_id, seat_id)?;
        store.detail(conversation_id)
    })
}

fn dispatch_remove_project_seat(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RemoveProjectSeatArgs = parse_args(args)?;
    to_json(remove_project_seat(core, &a.conversation_id, &a.seat_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaderNameArgs {
    #[serde(default)]
    name: Option<String>,
}

pub fn leader_name(core: &Core, name: Option<&str>) -> Result<String, String> {
    core.with_store(|store| match name {
        Some(name) => store.set_leader_name(name),
        None => Ok(store.leader_name()),
    })
}

fn dispatch_leader_name(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: LeaderNameArgs = parse_args(args)?;
    to_json(leader_name(core, a.name.as_deref()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameAgentArgs {
    agent_id: String,
    name: String,
}

pub fn rename_agent(core: &Core, agent_id: &str, name: &str) -> Result<String, String> {
    core.with_store(|store| store.rename_member(agent_id, name))
}

fn dispatch_rename_agent(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RenameAgentArgs = parse_args(args)?;
    to_json(rename_agent(core, &a.agent_id, &a.name))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameProjectSeatArgs {
    conversation_id: String,
    seat_id: String,
    label: String,
}

pub fn rename_project_seat(
    core: &Core,
    conversation_id: &str,
    seat_id: &str,
    label: &str,
) -> Result<String, String> {
    core.with_store(|store| store.rename_project_seat(conversation_id, seat_id, label))
}

fn dispatch_rename_project_seat(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RenameProjectSeatArgs = parse_args(args)?;
    to_json(rename_project_seat(
        core,
        &a.conversation_id,
        &a.seat_id,
        &a.label,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BindProjectSessionsArgs {
    conversation_id: String,
    bindings: Vec<BindingChoice>,
}

pub fn bind_project_sessions(
    core: &Core,
    conversation_id: &str,
    bindings: &[BindingChoice],
) -> Result<Vec<SessionBinding>, String> {
    core.with_store(|store| {
        for choice in bindings {
            let native = crate::project_sessions::clean(choice.native_session_id.as_deref());
            let cwd = crate::project_sessions::clean(choice.native_cwd.as_deref());
            if choice.target != "member" {
                return Err("绑定对象无效".into());
            }
            store
                .bind_member_session(
                    conversation_id,
                    &choice.agent_id,
                    native.as_deref(),
                    cwd.as_deref(),
                )
                .map_err(|error| {
                    format!(
                        "{}：{error}",
                        store.seat_name(conversation_id, &choice.agent_id)
                    )
                })?;
        }
        store.project_session_bindings(conversation_id)
    })
}

fn dispatch_bind_project_sessions(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: BindProjectSessionsArgs = parse_args(args)?;
    to_json(bind_project_sessions(core, &a.conversation_id, &a.bindings))
}

pub fn discussion_status_of(
    runtime: &crate::discussion::Runtime,
) -> Result<Option<Discussion>, String> {
    runtime.active()
}

#[allow(dead_code)] // 统一命令表与 GPUI 直连调用
pub fn discussion_status(core: &Core) -> Result<Option<Discussion>, String> {
    discussion_status_of(&core.discussion)
}

fn dispatch_discussion_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(discussion_status(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartDiscussionArgs {
    conversation_id: String,
    message_id: String,
    content: String,
    participants: Vec<String>,
    rounds: u32,
}

pub fn start_discussion_of(
    runtime: &Arc<crate::discussion::Runtime>,
    conversation_id: &str,
    message_id: &str,
    content: &str,
    participants: &[String],
    rounds: u32,
) -> Result<Discussion, String> {
    runtime.start(conversation_id, message_id, content, participants, rounds)
}

#[allow(dead_code)] // 统一命令表与 GPUI 直连调用
pub fn start_discussion(
    core: &Core,
    conversation_id: &str,
    message_id: &str,
    content: &str,
    participants: &[String],
    rounds: u32,
) -> Result<Discussion, String> {
    start_discussion_of(
        &core.discussion,
        conversation_id,
        message_id,
        content,
        participants,
        rounds,
    )
}

fn dispatch_start_discussion(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: StartDiscussionArgs = parse_args(args)?;
    to_json(start_discussion(
        core,
        &a.conversation_id,
        &a.message_id,
        &a.content,
        &a.participants,
        a.rounds,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelDiscussionArgs {
    id: String,
}

pub fn cancel_discussion_of(
    runtime: &crate::discussion::Runtime,
    id: &str,
) -> Result<Discussion, String> {
    runtime.cancel(id)
}

#[allow(dead_code)] // 统一命令表与 GPUI 直连调用
pub fn cancel_discussion(core: &Core, id: &str) -> Result<Discussion, String> {
    cancel_discussion_of(&core.discussion, id)
}

fn dispatch_cancel_discussion(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: CancelDiscussionArgs = parse_args(args)?;
    to_json(cancel_discussion(core, &a.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{dispatch, Caller};
    use crate::events::EventBus;
    use crate::shell::NoopShell;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn projects_entries_count_permissions_and_exec_modes_match() {
        let mut seen = HashSet::new();
        for entry in ENTRIES {
            assert!(seen.insert(entry.name), "duplicate command {}", entry.name);
            assert_eq!(entry.max_body, MAX_BODY);
        }
        assert_eq!(ENTRIES.len(), 20);
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.access == Access::Read)
                .count(),
            3
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.access == Access::Write)
                .count(),
            17
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.access == Access::DesktopOnly)
                .count(),
            0
        );
        assert_eq!(
            ENTRIES
                .iter()
                .filter(|entry| entry.exec == ExecMode::Blocking)
                .count(),
            1
        );
        assert_eq!(
            ENTRIES
                .iter()
                .find(|entry| entry.name == "cancel_discussion")
                .unwrap()
                .exec,
            ExecMode::Blocking
        );
    }

    #[test]
    fn project_args_deserialize_camel_case_and_defaults() {
        let bind_omitted: BindProjectArgs = parse_args(json!({"conversationId": "g1"})).unwrap();
        assert_eq!(bind_omitted.conversation_id, "g1");
        assert_eq!(bind_omitted.project_id, None);

        let coord: SetProjectCoordinatorArgs = parse_args(json!({
            "conversationId": "g1",
            "coordinator": {"agent": "codex-win"}
        }))
        .unwrap();
        assert_eq!(coord.coordinator.agent, "codex-win");
        assert_eq!(coord.coordinator.model, None);

        let seat: AddProjectSeatArgs =
            parse_args(json!({"conversationId": "g1", "agentId": "codex-win"})).unwrap();
        assert_eq!(seat.label, None);

        let leader: LeaderNameArgs = parse_args(Value::Null).unwrap();
        assert_eq!(leader.name, None);

        let bindings: BindProjectSessionsArgs = parse_args(json!({
            "conversationId": "g1",
            "bindings": [{"agentId": "codex-win", "target": "member"}]
        }))
        .unwrap();
        assert_eq!(bindings.bindings.len(), 1);
        assert_eq!(bindings.bindings[0].native_session_id, None);

        let disc: StartDiscussionArgs = parse_args(json!({
            "conversationId": "g1",
            "messageId": "m1",
            "content": "讨论一下",
            "participants": ["codex-win", "claude-win"],
            "rounds": 2
        }))
        .unwrap();
        assert_eq!(disc.rounds, 2);
        assert_eq!(disc.participants.len(), 2);
    }

    #[test]
    fn project_commands_dispatch_end_to_end_on_temp_core() {
        let dir = std::env::temp_dir().join(format!("tongxi-proj-cmd-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();

        assert_eq!(
            dispatch(&core, Caller::RemoteGateway, "leader_name", Value::Null).unwrap(),
            json!("Leader")
        );
        assert_eq!(
            dispatch(
                &core,
                Caller::Desktop,
                "leader_name",
                json!({"name": "队长"})
            )
            .unwrap(),
            json!("队长")
        );
        assert_eq!(
            dispatch(
                &core,
                Caller::RemoteGateway,
                "rename_agent",
                json!({"agentId": "codex-win", "name": "小码"})
            )
            .unwrap(),
            json!("小码")
        );
        assert_eq!(
            dispatch(
                &core,
                Caller::RemoteGateway,
                "discussion_status",
                Value::Null
            )
            .unwrap(),
            Value::Null
        );

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }
}
