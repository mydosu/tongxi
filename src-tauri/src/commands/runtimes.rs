//! 成员运行时控制、CLI 移交与会话级配置命令（S4c 主阵地）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY};
use crate::codex::{self, RuntimeSnapshot};
use crate::core::Core;
use crate::services;
use crate::store::ConversationDetail;
use serde::Deserialize;
use serde_json::Value;

pub const ENTRIES: &[CommandEntry] = &[
    CommandEntry {
        name: "codex_status",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_codex_status,
    },
    CommandEntry {
        name: "connect_codex",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_connect_codex,
    },
    CommandEntry {
        name: "set_session_cwd",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_set_session_cwd,
    },
];

pub fn codex_status_of(runtime: &codex::Runtime) -> RuntimeSnapshot {
    runtime.snapshot()
}

#[allow(dead_code)] // S6 切网关或 S5 统一命令表后直接调用
pub fn codex_status(core: &Core) -> RuntimeSnapshot {
    codex_status_of(&core.codex)
}

fn dispatch_codex_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(codex_status(core)))
}

pub fn connect_codex(core: &Core) -> Result<RuntimeSnapshot, String> {
    // 连接维护互斥：guard 覆盖整个连接过程，与维护/重启串行。
    let _guard = services::acquire(core, "codex-win", "connect")?;
    core.codex.connect()
}

fn dispatch_connect_codex(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_codex(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetSessionCwdArgs {
    conversation_id: String,
    agent_id: String,
    #[serde(default)]
    cwd: Option<String>,
}

pub fn set_session_cwd(
    core: &Core,
    conversation_id: &str,
    agent_id: &str,
    cwd: Option<&str>,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.set_session_cwd(conversation_id, agent_id, cwd)?;
        store.detail(conversation_id)
    })
}

fn dispatch_set_session_cwd(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetSessionCwdArgs = parse_args(args)?;
    to_json(set_session_cwd(
        core,
        &a.conversation_id,
        &a.agent_id,
        a.cwd.as_deref(),
    ))
}
