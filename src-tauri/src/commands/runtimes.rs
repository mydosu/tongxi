//! 成员运行时控制、CLI 移交与会话级配置命令（S4c 主阵地）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY};
use crate::codex::{self, RuntimeSnapshot};
use crate::core::Core;
use crate::events::EventBus;
use crate::store::{ConversationDetail, Message, RunRecord, Store};
use crate::{
    acp_transport, claude, cli_open, dsh, hermes, models, project_brain, service_updates, services,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Arc, Mutex};

const fn entry(
    name: &'static str,
    access: Access,
    exec: ExecMode,
    handler: fn(&Core, Value) -> Result<Value, DispatchError>,
) -> CommandEntry {
    CommandEntry {
        name,
        access,
        exec,
        max_body: MAX_BODY,
        handler,
    }
}

pub const ENTRIES: &[CommandEntry] = &[
    // S3 试点 3 条
    entry("codex_status", Access::Read, ExecMode::Fast, dispatch_codex_status),
    entry("connect_codex", Access::Write, ExecMode::Blocking, dispatch_connect_codex),
    entry("set_session_cwd", Access::Write, ExecMode::Fast, dispatch_set_session_cwd),
    // S4c 迁入 31 条
    entry("set_hud_bounds", Access::DesktopOnly, ExecMode::Blocking, dispatch_set_hud_bounds),
    entry("dsh_status", Access::Read, ExecMode::Fast, dispatch_dsh_status),
    entry("connect_dsh", Access::Write, ExecMode::Blocking, dispatch_connect_dsh),
    entry("disconnect_dsh", Access::Write, ExecMode::Blocking, dispatch_disconnect_dsh),
    entry("send_dsh_message", Access::Write, ExecMode::Fast, dispatch_send_dsh_message),
    entry("cancel_dsh_run", Access::Write, ExecMode::Fast, dispatch_cancel_dsh_run),
    entry("claude_status", Access::Read, ExecMode::Fast, dispatch_claude_status),
    entry("connect_claude", Access::Write, ExecMode::Blocking, dispatch_connect_claude),
    entry("disconnect_claude", Access::Write, ExecMode::Blocking, dispatch_disconnect_claude),
    entry("send_claude_message", Access::Write, ExecMode::Fast, dispatch_send_claude_message),
    entry("cancel_claude_run", Access::Write, ExecMode::Fast, dispatch_cancel_claude_run),
    entry("brain_wrap_up", Access::Write, ExecMode::Fast, dispatch_brain_wrap_up),
    entry("hermes_status", Access::Read, ExecMode::Fast, dispatch_hermes_status),
    entry("connect_hermes", Access::Write, ExecMode::Blocking, dispatch_connect_hermes),
    entry("disconnect_hermes", Access::Write, ExecMode::Blocking, dispatch_disconnect_hermes),
    entry("send_hermes_message", Access::Write, ExecMode::Fast, dispatch_send_hermes_message),
    entry("cancel_hermes_run", Access::Write, ExecMode::Fast, dispatch_cancel_hermes_run),
    entry("set_session_profile", Access::Write, ExecMode::Fast, dispatch_set_session_profile),
    entry("set_session_settings", Access::Write, ExecMode::Fast, dispatch_set_session_settings),
    entry("disconnect_codex", Access::Write, ExecMode::Blocking, dispatch_disconnect_codex),
    entry("send_codex_message", Access::Write, ExecMode::Fast, dispatch_send_codex_message),
    entry("cancel_codex_run", Access::Write, ExecMode::Blocking, dispatch_cancel_codex_run),
    entry("steer_agent_message", Access::Write, ExecMode::Blocking, dispatch_steer_agent_message),
    entry("open_in_cli", Access::DesktopOnly, ExecMode::Fast, dispatch_open_in_cli),
    entry(
        "set_agent_default_model",
        Access::DesktopOnly,
        ExecMode::Fast,
        dispatch_set_agent_default_model,
    ),
    entry("hermes_profiles", Access::Read, ExecMode::Fast, dispatch_hermes_profiles),
    entry("set_hermes_profile", Access::Write, ExecMode::Fast, dispatch_set_hermes_profile),
    entry("default_workspace", Access::Read, ExecMode::Fast, dispatch_default_workspace),
    entry("set_default_workspace", Access::Write, ExecMode::Fast, dispatch_set_default_workspace),
    entry("reclaim_cli_session", Access::Write, ExecMode::Fast, dispatch_reclaim_cli_session),
    entry("cli_handoffs", Access::Read, ExecMode::Fast, dispatch_cli_handoffs),
];

// ── 共享参数类型 ──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdArgs {
    conversation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationAgentArgs {
    conversation_id: String,
    agent_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendAgentMessageArgs {
    conversation_id: String,
    message_id: String,
    content: String,
}

// ── HUD 坐标（桌面专属）──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHudBoundsArgs {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

pub fn set_hud_bounds(
    core: &Core,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<bool, String> {
    core.shell.set_hud_bounds(x, y, width, height)
}

fn dispatch_set_hud_bounds(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetHudBoundsArgs = parse_args(args)?;
    to_json(set_hud_bounds(core, a.x, a.y, a.width, a.height))
}

// ── Codex ──

pub fn codex_status_of(runtime: &codex::Runtime) -> RuntimeSnapshot {
    runtime.snapshot()
}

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

pub fn disconnect_codex(core: &Core) -> Result<RuntimeSnapshot, String> {
    // store 原子 shutdown 标记挡群聊/项目、放行 privateRun；LockGuard 到命令结束才清。
    let _guard = services::acquire_shutdown(core, "codex-win")?;
    core.codex.stop();
    Ok(core.codex.snapshot())
}

fn dispatch_disconnect_codex(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_codex(core))
}

pub fn send_codex_message_with(
    runtime: &Arc<codex::Runtime>,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    runtime.send(conversation_id, message_id, content)
}

pub fn send_codex_message(
    core: &Core,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    send_codex_message_with(&core.codex, conversation_id, message_id, content)
}

fn dispatch_send_codex_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendAgentMessageArgs = parse_args(args)?;
    to_json(send_codex_message(core, &a.conversation_id, &a.message_id, &a.content))
}

pub fn cancel_codex_run_with(
    runtime: &codex::Runtime,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    runtime.cancel(conversation_id)
}

pub fn cancel_codex_run(core: &Core, conversation_id: &str) -> Result<RuntimeSnapshot, String> {
    cancel_codex_run_with(&core.codex, conversation_id)
}

fn dispatch_cancel_codex_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_codex_run(core, &a.conversation_id))
}

// ── DSH ──

pub fn dsh_status_of(runtime: &dsh::Runtime) -> RuntimeSnapshot {
    runtime.snapshot()
}

pub fn dsh_status(core: &Core) -> RuntimeSnapshot {
    dsh_status_of(&core.dsh)
}

fn dispatch_dsh_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(dsh_status(core)))
}

pub fn connect_dsh(core: &Core) -> Result<RuntimeSnapshot, String> {
    // 连接维护互斥：guard 覆盖整个连接过程，与维护/重启串行。
    let _guard = services::acquire(core, "dsh-win", "connect")?;
    core.dsh.connect()
}

fn dispatch_connect_dsh(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_dsh(core))
}

pub fn disconnect_dsh(core: &Core) -> Result<RuntimeSnapshot, String> {
    // store 原子 shutdown 标记挡群聊/项目、放行 privateRun；LockGuard 到命令结束才清。
    let _guard = services::acquire_shutdown(core, "dsh-win")?;
    core.dsh.stop();
    Ok(core.dsh.snapshot())
}

fn dispatch_disconnect_dsh(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_dsh(core))
}

pub fn send_dsh_message_with(
    runtime: &dsh::Runtime,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    runtime.send(conversation_id, message_id, content)
}

pub fn send_dsh_message(
    core: &Core,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    send_dsh_message_with(&core.dsh, conversation_id, message_id, content)
}

fn dispatch_send_dsh_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendAgentMessageArgs = parse_args(args)?;
    to_json(send_dsh_message(core, &a.conversation_id, &a.message_id, &a.content))
}

pub fn cancel_dsh_run_with(
    runtime: &dsh::Runtime,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    runtime.cancel(conversation_id)
}

pub fn cancel_dsh_run(core: &Core, conversation_id: &str) -> Result<RuntimeSnapshot, String> {
    cancel_dsh_run_with(&core.dsh, conversation_id)
}

fn dispatch_cancel_dsh_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_dsh_run(core, &a.conversation_id))
}

// ── Claude & 主脑交接 ──

pub fn claude_status_of(runtime: &claude::Runtime) -> RuntimeSnapshot {
    runtime.snapshot()
}

pub fn claude_status(core: &Core) -> RuntimeSnapshot {
    claude_status_of(&core.claude)
}

fn dispatch_claude_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(claude_status(core)))
}

pub fn connect_claude(core: &Core) -> Result<RuntimeSnapshot, String> {
    let _guard = services::acquire(core, claude::AGENT_ID, "connect")?;
    core.claude.connect()
}

fn dispatch_connect_claude(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_claude(core))
}

pub fn disconnect_claude(core: &Core) -> Result<RuntimeSnapshot, String> {
    let _guard = services::acquire_shutdown(core, claude::AGENT_ID)?;
    core.claude.stop();
    Ok(core.claude.snapshot())
}

fn dispatch_disconnect_claude(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_claude(core))
}

pub fn send_claude_message_with(
    runtime: &claude::Runtime,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    runtime.send(conversation_id, message_id, content)
}

pub fn send_claude_message(
    core: &Core,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    send_claude_message_with(&core.claude, conversation_id, message_id, content)
}

fn dispatch_send_claude_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendAgentMessageArgs = parse_args(args)?;
    to_json(send_claude_message(core, &a.conversation_id, &a.message_id, &a.content))
}

pub fn cancel_claude_run_with(
    runtime: &claude::Runtime,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    runtime.cancel(conversation_id)
}

pub fn cancel_claude_run(core: &Core, conversation_id: &str) -> Result<RuntimeSnapshot, String> {
    cancel_claude_run_with(&core.claude, conversation_id)
}

fn dispatch_cancel_claude_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_claude_run(core, &a.conversation_id))
}

pub fn brain_wrap_up_with(courier: &project_brain::Courier, conversation_id: &str) -> bool {
    courier.wrap_up(conversation_id)
}

pub fn brain_wrap_up(core: &Core, conversation_id: &str) -> bool {
    brain_wrap_up_with(&core.courier, conversation_id)
}

fn dispatch_brain_wrap_up(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(Ok(brain_wrap_up(core, &a.conversation_id)))
}

// ── Hermes ──

pub fn hermes_status_of(runtime: &hermes::Runtime) -> RuntimeSnapshot {
    runtime.snapshot()
}

pub fn hermes_status(core: &Core) -> RuntimeSnapshot {
    hermes_status_of(&core.hermes)
}

fn dispatch_hermes_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(hermes_status(core)))
}

pub fn connect_hermes(core: &Core) -> Result<RuntimeSnapshot, String> {
    // 连接维护互斥：guard 覆盖整个连接过程，与维护/重启串行。
    let _guard = services::acquire(core, "hermes-win", "connect")?;
    core.hermes.connect()
}

fn dispatch_connect_hermes(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_hermes(core))
}

pub fn disconnect_hermes(core: &Core) -> Result<RuntimeSnapshot, String> {
    // store 原子 shutdown 标记挡群聊/项目、放行 privateRun；LockGuard 到命令结束才清。
    let _guard = services::acquire_shutdown(core, "hermes-win")?;
    core.hermes.stop();
    Ok(core.hermes.snapshot())
}

fn dispatch_disconnect_hermes(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_hermes(core))
}

pub fn send_hermes_message_with(
    runtime: &Arc<hermes::Runtime>,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    runtime.send(conversation_id, message_id, content)
}

pub fn send_hermes_message(
    core: &Core,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    send_hermes_message_with(&core.hermes, conversation_id, message_id, content)
}

fn dispatch_send_hermes_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendAgentMessageArgs = parse_args(args)?;
    to_json(send_hermes_message(core, &a.conversation_id, &a.message_id, &a.content))
}

pub fn cancel_hermes_run_with(
    runtime: &hermes::Runtime,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    runtime.cancel(conversation_id)
}

pub fn cancel_hermes_run(core: &Core, conversation_id: &str) -> Result<RuntimeSnapshot, String> {
    cancel_hermes_run_with(&core.hermes, conversation_id)
}

fn dispatch_cancel_hermes_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_hermes_run(core, &a.conversation_id))
}

// ── 插话 & 会话级配置 ──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SteerAgentMessageArgs {
    agent_id: String,
    conversation_id: String,
    message_id: String,
    content: String,
}

pub fn steer_agent_message(
    core: &Core,
    agent_id: &str,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<Message, String> {
    match agent_id {
        "codex-win" => core.codex.steer(conversation_id, content, message_id)?,
        "claude-win" => core.claude.steer(conversation_id, content, message_id)?,
        _ => return Err("NO_NATIVE_STEER".into()),
    }
    core.with_store(|store| store.save_delivered_message(conversation_id, message_id, content))
}

fn dispatch_steer_agent_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SteerAgentMessageArgs = parse_args(args)?;
    to_json(steer_agent_message(
        core,
        &a.agent_id,
        &a.conversation_id,
        &a.message_id,
        &a.content,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetSessionProfileArgs {
    id: String,
    agent_id: String,
    #[serde(default)]
    profile: Option<String>,
}

pub fn set_session_profile(
    core: &Core,
    id: &str,
    agent_id: &str,
    profile: Option<String>,
) -> Result<ConversationDetail, String> {
    if agent_id != "hermes-win" {
        return Err("目前只有 Hermes 能按会话选 profile".into());
    }
    let profile = profile.filter(|name| !name.is_empty());
    if let Some(name) = profile.as_deref() {
        if !service_updates::hermes_profiles().iter().any(|option| option == name) {
            return Err(format!("本机没有 Hermes profile「{name}」"));
        }
    }
    core.hermes.guard(id, || {
        core.with_store(|store| store.set_session_profile(id, agent_id, profile.as_deref()))
    })
}

fn dispatch_set_session_profile(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetSessionProfileArgs = parse_args(args)?;
    to_json(set_session_profile(core, &a.id, &a.agent_id, a.profile))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetSessionSettingsArgs {
    id: String,
    agent_id: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    reasoning_effort: Option<String>,
}

pub fn set_session_settings(
    core: &Core,
    id: &str,
    agent_id: &str,
    model: Option<String>,
    reasoning_effort: Option<String>,
) -> Result<ConversationDetail, String> {
    if let Some(snapshot) = core.runtime_snapshot(agent_id) {
        if snapshot.connection == "connected" {
            models::validate_selection(
                &snapshot.models,
                model.as_deref().filter(|value| !value.is_empty()),
                reasoning_effort
                    .as_deref()
                    .filter(|value| !value.is_empty()),
                snapshot.default_model.as_deref(),
            )?;
        }
    }
    // A running turn owns its admission snapshot; edits target the next turn.
    core.with_store(|store| store.set_session_settings(id, agent_id, model, reasoning_effort))
}

fn dispatch_set_session_settings(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetSessionSettingsArgs = parse_args(args)?;
    to_json(set_session_settings(
        core,
        &a.id,
        &a.agent_id,
        a.model,
        a.reasoning_effort,
    ))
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

// ── CLI 移交与收回 ──

pub(crate) fn cli_handoffs_from(store: &Arc<Mutex<Store>>) -> Vec<Value> {
    let store = store.lock().unwrap();
    store
        .cli_handoffs
        .iter()
        .map(|(conversation, agent)| serde_json::json!({"conversation_id":conversation,"agent_id":agent}))
        .collect()
}

pub(crate) fn emit_cli_handoffs_with(store: &Arc<Mutex<Store>>, events: &EventBus) {
    events.emit("cli-handoffs", &cli_handoffs_from(store));
}

pub(crate) fn watch_cli(
    store: Arc<Mutex<Store>>,
    events: Arc<EventBus>,
    window: cli_open::Window,
    conversation_id: String,
    agent_id: String,
) {
    std::thread::spawn(move || {
        window.wait();
        let imported = cli_open::finish(&store, &conversation_id, &agent_id);
        events.emit(
            "cli-returned",
            &serde_json::json!({"conversation_id":conversation_id,"agent_id":agent_id,"imported":imported}),
        );
        emit_cli_handoffs_with(&store, &events);
    });
}

pub fn cli_handoffs(core: &Core) -> Vec<Value> {
    cli_handoffs_from(&core.store)
}

fn dispatch_cli_handoffs(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(cli_handoffs(core)))
}

pub fn open_in_cli(core: &Core, conversation_id: &str, agent_id: &str) -> Result<(), String> {
    core.native_snapshot(agent_id)?;
    // 先登记移交（之后不会再开始新回复），再确认当前没有进行中的回复。
    let target = core.with_store(|store| {
        cli_open::begin(store, &core.directory, conversation_id, agent_id)
    })?;
    let undo = |error: String| {
        if let Ok(mut store) = core.store.lock() {
            let _ = store.clear_cli_handoff(conversation_id, agent_id);
        }
        Err(error)
    };
    if core.native_snapshot(agent_id)?.runs.iter().any(|run| {
        run.record.conversation_id == conversation_id
            && matches!(run.record.status.as_str(), "starting" | "running" | "cancelling")
    }) {
        return undo("这条会话正在回复，请等回复结束或停止后再在 CLI 中打开".into());
    }
    match agent_id {
        "codex-win" => core.codex.release_native(&target.native),
        "dsh-win" => core.dsh.release_native(&target.native),
        "claude-win" => core.claude.release_native(&target.native),
        "opencode-win" => core.opencode.release_native(&target.native),
        "antigravity-win" => core.antigravity.release_native(&target.native),
        _ => core.hermes.release_native(&target.native),
    }
    let executable = match agent_id {
        "codex-win" => codex::discover_executable(),
        "claude-win" => claude::discover_executable(),
        "antigravity-win" => acp_transport::Target::antigravity_exe(),
        _ => None,
    };
    let (window, pid) =
        match cli_open::launch(&target, agent_id, executable.as_deref(), conversation_id) {
            Ok(launched) => launched,
            Err(error) => return undo(error),
        };
    core.with_store(|store| store.set_cli_handoff_pid(conversation_id, agent_id, pid))?;
    emit_cli_handoffs_with(&core.store, &core.events);
    watch_cli(
        core.store.clone(),
        core.events.clone(),
        window,
        conversation_id.to_string(),
        agent_id.to_string(),
    );
    Ok(())
}

fn dispatch_open_in_cli(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationAgentArgs = parse_args(args)?;
    to_json(open_in_cli(core, &a.conversation_id, &a.agent_id))
}

pub fn reclaim_cli_session(
    core: &Core,
    conversation_id: &str,
    agent_id: &str,
) -> Result<(), String> {
    core.with_store(|store| cli_open::reclaim(store, conversation_id, agent_id))
}

fn dispatch_reclaim_cli_session(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationAgentArgs = parse_args(args)?;
    to_json(reclaim_cli_session(core, &a.conversation_id, &a.agent_id))
}

// ── 全局默认模型 / Hermes Profile / 默认工作区 ──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetAgentDefaultModelArgs {
    agent_id: String,
    #[serde(default)]
    model: Option<String>,
}

pub fn set_agent_default_model_with(
    hermes: &hermes::Runtime,
    opencode: &hermes::Runtime,
    antigravity: &hermes::Runtime,
    agent_id: &str,
    model: Option<&str>,
) -> Result<(), String> {
    match agent_id {
        "hermes-win" => hermes.set_default_model(model),
        "opencode-win" => opencode.set_default_model(model),
        "antigravity-win" => antigravity.set_default_model(model),
        _ => Err("暂只支持为 Hermes、OpenCode、Antigravity 设置同席默认模型".into()),
    }
}

pub fn set_agent_default_model(
    core: &Core,
    agent_id: &str,
    model: Option<&str>,
) -> Result<(), String> {
    set_agent_default_model_with(
        &core.hermes,
        &core.opencode,
        &core.antigravity,
        agent_id,
        model,
    )
}

fn dispatch_set_agent_default_model(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetAgentDefaultModelArgs = parse_args(args)?;
    to_json(set_agent_default_model(
        core,
        &a.agent_id,
        a.model.as_deref(),
    ))
}

pub fn hermes_profiles() -> Value {
    serde_json::json!({
        "current": service_updates::hermes_profile(),
        "options": service_updates::hermes_profiles(),
    })
}

fn dispatch_hermes_profiles(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(hermes_profiles()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetHermesProfileArgs {
    #[serde(default)]
    profile: Option<String>,
}

pub fn set_hermes_profile(core: &Core, profile: Option<String>) -> Result<(), String> {
    let profile = profile.filter(|name| !name.is_empty());
    if let Some(name) = profile.as_deref() {
        if !service_updates::hermes_profiles().iter().any(|option| option == name) {
            return Err(format!("本机没有 Hermes profile「{name}」"));
        }
    }
    core.hermes.disconnect_idle()?;
    core.with_store(|store| store.set_hermes_profile(profile.as_deref()))?;
    service_updates::set_hermes_profile(profile);
    Ok(())
}

fn dispatch_set_hermes_profile(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetHermesProfileArgs = parse_args(args)?;
    to_json(set_hermes_profile(core, a.profile))
}

pub fn default_workspace(core: &Core) -> Result<Option<String>, String> {
    core.with_store(|store| Ok(store.default_workspace()))
}

fn dispatch_default_workspace(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(default_workspace(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetDefaultWorkspaceArgs {
    #[serde(default)]
    path: Option<String>,
}

pub fn set_default_workspace(core: &Core, path: Option<&str>) -> Result<(), String> {
    core.with_store(|store| store.set_default_workspace(path))
}

fn dispatch_set_default_workspace(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SetDefaultWorkspaceArgs = parse_args(args)?;
    to_json(set_default_workspace(core, a.path.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{dispatch, meta, Caller};
    use crate::core::Core;
    use crate::shell::NoopShell;
    use std::collections::HashSet;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tongxi-cmd-runtimes-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn entries_count_permissions_and_exec_modes_match() {
        assert_eq!(ENTRIES.len(), 34);
        let mut seen = HashSet::new();
        for item in ENTRIES {
            assert!(seen.insert(item.name), "duplicate entry {}", item.name);
        }

        // DesktopOnly
        for name in ["set_hud_bounds", "open_in_cli", "set_agent_default_model"] {
            let entry = meta(name).expect(name);
            assert_eq!(entry.access, Access::DesktopOnly, "{name}");
        }
        assert_eq!(meta("set_hud_bounds").unwrap().exec, ExecMode::Blocking);
        assert_eq!(meta("open_in_cli").unwrap().exec, ExecMode::Fast);
        assert_eq!(meta("set_agent_default_model").unwrap().exec, ExecMode::Fast);

        // Read
        for name in [
            "codex_status",
            "dsh_status",
            "claude_status",
            "hermes_status",
            "hermes_profiles",
            "default_workspace",
            "cli_handoffs",
        ] {
            let entry = meta(name).expect(name);
            assert_eq!(entry.access, Access::Read, "{name}");
            assert_eq!(entry.exec, ExecMode::Fast, "{name}");
        }

        // Blocking Write
        for name in [
            "connect_codex",
            "disconnect_codex",
            "cancel_codex_run",
            "connect_dsh",
            "disconnect_dsh",
            "connect_claude",
            "disconnect_claude",
            "connect_hermes",
            "disconnect_hermes",
            "steer_agent_message",
        ] {
            let entry = meta(name).expect(name);
            assert_eq!(entry.access, Access::Write, "{name}");
            assert_eq!(entry.exec, ExecMode::Blocking, "{name}");
        }
    }

    #[test]
    fn args_deserialization_and_gateway_desktop_only_guards() {
        let dir = temp_dir("dispatch");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();

        // DesktopOnly 命令在远程网关必须被 Forbidden 拒绝
        for name in ["set_hud_bounds", "open_in_cli", "set_agent_default_model"] {
            let err = dispatch(&core, Caller::RemoteGateway, name, Value::Null).unwrap_err();
            assert!(matches!(err, DispatchError::Forbidden), "{name}: {err:?}");
        }

        // Desktop 调用 set_hud_bounds 走 NoopShell 返回 Err("desktop window unavailable") -> Failed
        let err = dispatch(
            &core,
            Caller::Desktop,
            "set_hud_bounds",
            serde_json::json!({"x": 10.0, "y": 20.0, "width": 300.0, "height": 400.0}),
        )
        .unwrap_err();
        assert!(matches!(err, DispatchError::Failed(_)));

        // Desktop 调用 set_agent_default_model（含 Option::None 缺省）
        let ok = dispatch(
            &core,
            Caller::Desktop,
            "set_agent_default_model",
            serde_json::json!({"agentId": "hermes-win"}),
        )
        .unwrap();
        assert_eq!(ok, Value::Null);

        // camelCase + Option default: set_default_workspace / default_workspace
        let ws = dispatch(&core, Caller::RemoteGateway, "default_workspace", Value::Null).unwrap();
        assert_eq!(ws, Value::Null);
        let ws_path = dir.to_string_lossy().to_string();
        dispatch(
            &core,
            Caller::RemoteGateway,
            "set_default_workspace",
            serde_json::json!({"path": ws_path}),
        )
        .unwrap();
        let ws_after =
            dispatch(&core, Caller::RemoteGateway, "default_workspace", Value::Null).unwrap();
        assert_eq!(ws_after, serde_json::json!(dir.to_string_lossy()));

        // set_session_settings / set_session_profile / set_hermes_profile 缺省字段解析验证
        let settings_args: SetSessionSettingsArgs = parse_args(serde_json::json!({
            "id": "conv-1",
            "agentId": "codex-win",
            "reasoningEffort": "high"
        }))
        .unwrap();
        assert_eq!(settings_args.id, "conv-1");
        assert_eq!(settings_args.agent_id, "codex-win");
        assert_eq!(settings_args.model, None);
        assert_eq!(settings_args.reasoning_effort.as_deref(), Some("high"));

        let profile_args: SetSessionProfileArgs =
            parse_args(serde_json::json!({"id": "conv-1", "agentId": "hermes-win"})).unwrap();
        assert_eq!(profile_args.profile, None);

        let hermes_profile_args: SetHermesProfileArgs = parse_args(Value::Null).unwrap();
        assert_eq!(hermes_profile_args.profile, None);

        // steer_agent_message 非原生支持成员返回 NO_NATIVE_STEER
        let err = dispatch(
            &core,
            Caller::RemoteGateway,
            "steer_agent_message",
            serde_json::json!({
                "agentId": "hermes-win",
                "conversationId": "c1",
                "messageId": "m1",
                "content": "hi"
            }),
        )
        .unwrap_err();
        assert!(matches!(err, DispatchError::Failed(msg) if msg == "NO_NATIVE_STEER"));

        // cli_handoffs 返回空数组
        let handoffs = dispatch(&core, Caller::RemoteGateway, "cli_handoffs", Value::Null).unwrap();
        assert_eq!(handoffs, serde_json::json!([]));

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
