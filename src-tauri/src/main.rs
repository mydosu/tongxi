#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod folder_picker;
mod quota;
#[cfg_attr(not(test), allow(dead_code))] // S6 网关切入前，dispatch/ENTRIES 仅在单测中被调用
mod commands;
mod core;
mod events;
mod shell;
mod tauri_shell;
mod project_inquiries;
mod project_brain;
mod brain_watch;
mod project_requests;
mod prompts;
mod quota_reset;
mod cli_open;
mod cli_transcript;
mod acp_transport;
mod agent_setup;
mod albion;
mod albion_openai;
#[cfg(test)]
mod attachment_tests;
mod attachments;
mod avatars;
mod backgrounds;
#[cfg(test)]
mod chat_question_tests;
mod chat_questions;
mod chat_text;
mod claude;
mod clients;
mod companion;
mod codex;
mod conversation_cleanup;
mod goat;
mod discussion;
mod dsh;
mod group_store;
mod hermes;
mod opencode;
mod antigravity;
mod updater;
mod diagnostics;
mod models;
mod process_scope;
mod project_memory;
mod project_sessions;
mod project_store;
mod project_tools;
mod project_worktree;
mod pricing;
mod projects;
mod remote_gateway;
mod rpc;
mod service_apply;
mod service_install;
mod service_plans;
mod service_updates;
mod services;
mod store;

use std::sync::{Arc, Mutex};
use store::{Agent, Conversation, ConversationDetail, Message, Store};
use tauri::{Manager, State};

pub(crate) struct AppState {
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) core: Arc<core::Core>,
    directory: std::path::PathBuf,
}

/// 按逻辑像素设置 HUD 窗口的位置与尺寸（前端算好绝对 bounds 交过来）。
#[tauri::command]
async fn set_hud_bounds(
    app: tauri::AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<bool, String> {
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        commands::runtimes::set_hud_bounds(&core, x, y, width, height)
    })
    .await
    .map_err(|_| "设置 HUD 坐标异常".to_string())?
}

/// HUD 开关。前端按 `enabled` 传目标状态，返回实际状态。
#[tauri::command]
async fn set_hud_enabled(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    let _ = app;
    commands::desktop::set_hud_enabled(&state.core, enabled)
}

#[tauri::command]
fn dsh_status(runtime: State<'_, Arc<dsh::Runtime>>) -> codex::RuntimeSnapshot {
    commands::runtimes::dsh_status_of(&runtime)
}
#[tauri::command]
async fn connect_dsh(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<dsh::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::connect_dsh(&core))
        .await
        .map_err(|_| "DSH 连接任务异常".to_string())?
}
#[tauri::command]
async fn disconnect_dsh(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<dsh::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::disconnect_dsh(&core))
        .await
        .map_err(|_| "DSH 停止任务异常".to_string())?
}
#[tauri::command]
fn send_dsh_message(
    runtime: State<'_, Arc<dsh::Runtime>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<store::RunRecord, String> {
    commands::runtimes::send_dsh_message_with(&runtime, &conversation_id, &message_id, &content)
}
#[tauri::command]
fn cancel_dsh_run(
    runtime: State<'_, Arc<dsh::Runtime>>,
    conversation_id: String,
) -> Result<codex::RuntimeSnapshot, String> {
    commands::runtimes::cancel_dsh_run_with(&runtime, &conversation_id)
}

#[tauri::command]
fn claude_status(runtime: State<'_, Arc<claude::Runtime>>) -> codex::RuntimeSnapshot {
    commands::runtimes::claude_status_of(&runtime)
}
#[tauri::command]
async fn connect_claude(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<claude::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::connect_claude(&core))
        .await
        .map_err(|_| "Claude 连接任务异常".to_string())?
}
#[tauri::command]
async fn disconnect_claude(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<claude::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::disconnect_claude(&core))
        .await
        .map_err(|_| "Claude 停止任务异常".to_string())?
}
#[tauri::command]
fn send_claude_message(
    runtime: State<'_, Arc<claude::Runtime>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<store::RunRecord, String> {
    commands::runtimes::send_claude_message_with(&runtime, &conversation_id, &message_id, &content)
}
/// 停主脑前先让它写交接；它没在回复就返回 false，由前端直接停。
#[tauri::command]
fn brain_wrap_up(courier: State<'_, Arc<project_brain::Courier>>, conversation_id: String) -> bool {
    commands::runtimes::brain_wrap_up_with(&courier, &conversation_id)
}

/// 关同席：有主脑正在回复就先让它写交接，写完（最多两分钟）再退出；等的时候再关一次直接退出。
fn quit(app: &tauri::AppHandle) {
    if let Some(core) = app.try_state::<Arc<core::Core>>() {
        core.request_quit();
    }
}

#[tauri::command]
fn cancel_claude_run(
    runtime: State<'_, Arc<claude::Runtime>>,
    conversation_id: String,
) -> Result<codex::RuntimeSnapshot, String> {
    commands::runtimes::cancel_claude_run_with(&runtime, &conversation_id)
}

#[tauri::command]
fn codex_status(runtime: State<'_, Arc<codex::Runtime>>) -> codex::RuntimeSnapshot {
    commands::runtimes::codex_status_of(&runtime)
}

#[tauri::command]
fn hermes_status(runtime: State<'_, Arc<hermes::Runtime>>) -> codex::RuntimeSnapshot {
    commands::runtimes::hermes_status_of(&runtime)
}
#[tauri::command]
async fn connect_hermes(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<hermes::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::connect_hermes(&core))
        .await
        .map_err(|_| "Hermes 连接任务异常".to_string())?
}
#[tauri::command]
async fn disconnect_hermes(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<hermes::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::disconnect_hermes(&core))
        .await
        .map_err(|_| "Hermes 停止任务异常".to_string())?
}
#[tauri::command]
fn send_hermes_message(
    runtime: State<'_, Arc<hermes::Runtime>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<store::RunRecord, String> {
    commands::runtimes::send_hermes_message_with(&runtime, &conversation_id, &message_id, &content)
}
#[tauri::command]
fn cancel_hermes_run(
    runtime: State<'_, Arc<hermes::Runtime>>,
    conversation_id: String,
) -> Result<codex::RuntimeSnapshot, String> {
    commands::runtimes::cancel_hermes_run_with(&runtime, &conversation_id)
}
/// 某条会话（私聊或群聊）里 Hermes 用哪个 profile；null＝跟随 Hermes 卡片上的默认。下一条消息生效。
#[tauri::command]
fn set_session_profile(
    state: State<'_, AppState>,
    hermes: State<'_, Arc<hermes::Runtime>>,
    id: String,
    agent_id: String,
    profile: Option<String>,
) -> Result<ConversationDetail, String> {
    let _ = &hermes;
    commands::runtimes::set_session_profile(&state.core, &id, &agent_id, profile)
}

#[tauri::command]
fn set_session_settings(
    state: State<'_, AppState>,
    app: tauri::AppHandle,
    id: String,
    agent_id: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
) -> Result<ConversationDetail, String> {
    let _ = &app;
    commands::runtimes::set_session_settings(&state.core, &id, &agent_id, model, reasoning_effort)
}

#[tauri::command]
async fn connect_codex(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<codex::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::connect_codex(&core))
        .await
        .map_err(|_| "连接任务异常".to_string())?
}

#[tauri::command]
async fn disconnect_codex(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<codex::Runtime>>,
    lock: State<'_, services::MaintenanceLock>,
) -> Result<codex::RuntimeSnapshot, String> {
    let _ = (&runtime, &lock);
    let core = app.state::<Arc<core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || commands::runtimes::disconnect_codex(&core))
        .await
        .map_err(|_| "停止任务异常".to_string())?
}

#[tauri::command]
fn send_codex_message(
    runtime: State<'_, Arc<codex::Runtime>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<store::RunRecord, String> {
    commands::runtimes::send_codex_message_with(&runtime, &conversation_id, &message_id, &content)
}

#[tauri::command]
async fn cancel_codex_run(
    runtime: State<'_, Arc<codex::Runtime>>,
    conversation_id: String,
) -> Result<codex::RuntimeSnapshot, String> {
    let runtime = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        commands::runtimes::cancel_codex_run_with(&runtime, &conversation_id)
    })
    .await
    .map_err(|_| "取消任务异常".to_string())?
}

/// 回复进行中插话。Codex（turn/steer）与 Claude（写入运行中会话）原生支持，不打断当前回复；
/// 其他成员返回 NO_NATIVE_STEER，由界面改为“先打断再发送”。插话成功后作为用户消息存入会话。
#[tauri::command]
async fn steer_agent_message(
    state: State<'_, AppState>,
    codex: State<'_, Arc<codex::Runtime>>,
    claude: State<'_, Arc<claude::Runtime>>,
    agent_id: String,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<store::Message, String> {
    let _ = (&codex, &claude);
    let core = state.core.clone();
    tauri::async_runtime::spawn_blocking(move || {
        commands::runtimes::steer_agent_message(
            &core,
            &agent_id,
            &conversation_id,
            &message_id,
            &content,
        )
    })
    .await
    .map_err(|_| "插话异常".to_string())?
}

pub(crate) fn native_snapshot(
    app: &tauri::AppHandle,
    agent: &str,
) -> Result<codex::RuntimeSnapshot, String> {
    app.state::<Arc<core::Core>>().native_snapshot(agent)
}

/// 把这条原生会话移交给该成员自己的 CLI：同席暂停使用、卸下已载入的会话，新终端里的 CLI 续上同一条会话。
/// CLI 窗口关闭后自动收回。回复进行中不移交，免得两边同时写同一条会话。
#[tauri::command]
fn open_in_cli(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    agent_id: String,
) -> Result<(), String> {
    let _ = &app;
    commands::runtimes::open_in_cli(&state.core, &conversation_id, &agent_id)
}

/// 同席启动时：还开着的 CLI 窗口继续盯着；已经关掉的立刻收回（补上 CLI 里的对话）。
fn restore_cli_handoffs(app: &tauri::AppHandle) {
    let core = app.state::<Arc<core::Core>>().inner().clone();
    let saved = core
        .store
        .lock()
        .ok()
        .and_then(|store| store.saved_cli_handoffs().ok())
        .unwrap_or_default();
    for (conversation_id, agent_id, _, pid, _) in saved {
        match cli_open::Window::attach(pid) {
            Some(window) => commands::runtimes::watch_cli(
                core.store.clone(),
                core.events.clone(),
                window,
                conversation_id,
                agent_id,
            ),
            None => {
                let core = core.clone();
                std::thread::spawn(move || {
                    cli_open::finish(&core.store, &conversation_id, &agent_id);
                    commands::runtimes::emit_cli_handoffs_with(&core.store, &core.events);
                });
            }
        }
    }
}

/// 同席给成员定的默认模型：会话没单独选模型时使用（目前用于 Hermes）。传 null 清除，回到 harness 默认。
#[tauri::command]
fn set_agent_default_model(
    hermes: State<'_, Arc<hermes::Runtime>>,
    opencode: State<'_, opencode::Runtime>,
    antigravity: State<'_, antigravity::Runtime>,
    agent_id: String,
    model: Option<String>,
) -> Result<(), String> {
    commands::runtimes::set_agent_default_model_with(
        &hermes,
        &opencode.0,
        &antigravity.0,
        &agent_id,
        model.as_deref(),
    )
}

/// 同席里 Hermes 用的 profile：当前选择（null＝Hermes 默认）和本机可选的 profile 名。
#[tauri::command]
fn hermes_profiles() -> serde_json::Value {
    commands::runtimes::hermes_profiles()
}

/// 换 Hermes profile：断开 Hermes，下次连接起用新 profile（有回复在跑就拒绝）。传 null 回到 Hermes 默认。
#[tauri::command]
fn set_hermes_profile(
    state: State<'_, AppState>,
    hermes: State<'_, Arc<hermes::Runtime>>,
    profile: Option<String>,
) -> Result<(), String> {
    let _ = &hermes;
    commands::runtimes::set_hermes_profile(&state.core, profile)
}

#[tauri::command]
fn default_workspace(state: State<'_, AppState>) -> Result<Option<String>, String> {
    commands::runtimes::default_workspace(&state.core)
}

#[tauri::command]
fn set_default_workspace(state: State<'_, AppState>, path: Option<String>) -> Result<(), String> {
    commands::runtimes::set_default_workspace(&state.core, path.as_deref())
}

#[tauri::command]
fn set_session_cwd(
    state: State<'_, AppState>,
    conversation_id: String,
    agent_id: String,
    cwd: Option<String>,
) -> Result<store::ConversationDetail, String> {
    commands::runtimes::set_session_cwd(&state.core, &conversation_id, &agent_id, cwd.as_deref())
}

/// 主动收回：结束 CLI 窗口，会话回到同席。
#[tauri::command]
fn reclaim_cli_session(
    state: State<'_, AppState>,
    conversation_id: String,
    agent_id: String,
) -> Result<(), String> {
    commands::runtimes::reclaim_cli_session(&state.core, &conversation_id, &agent_id)
}

#[tauri::command]
fn cli_handoffs(app: tauri::AppHandle) -> Vec<serde_json::Value> {
    commands::runtimes::cli_handoffs(&app.state::<Arc<core::Core>>())
}

fn with_store<T>(
    state: &State<'_, AppState>,
    action: impl FnOnce(&mut Store) -> Result<T, String>,
) -> Result<T, String> {
    let mut store = state
        .store
        .lock()
        .map_err(|_| "本地数据暂不可用，请重启软件".to_string())?;
    action(&mut store)
}

/// 成员名单；陪伴的名字、介绍和头像按用户自己的配置来。
#[tauri::command]
fn list_agents(state: State<'_, AppState>) -> Vec<Agent> {
    let (companion, names, faces) = match state.store.lock() {
        Ok(store) => (
            Some(store.companion()),
            store::agents().into_iter().map(|agent| (agent.id.clone(), store.member_name(&agent.id))).collect::<Vec<_>>(),
            store::agents().into_iter().map(|agent| (agent.id.clone(), store.custom_avatar(&agent.id))).collect::<Vec<_>>(),
        ),
        Err(_) => (None, Vec::new(), Vec::new()),
    };
    store::agents()
        .into_iter()
        .map(|mut agent| {
            if let Some(name) = names.iter().find(|(id, _)| *id == agent.id).map(|(_, name)| name.clone()) {
                agent.name = name;
            }
            // 头像：用户换过的 > 成员的原生图标 > 无（界面画字母头像）。
            agent.avatar = faces
                .iter()
                .find(|(id, _)| *id == agent.id)
                .and_then(|(_, face)| face.clone())
                .or_else(|| avatars::native(&agent.id, Some(&state.directory)));
            if let (true, Some(config)) = (agent.id == "albion-wsl", &companion) {
                agent.name = config.name.clone();
                agent.subtitle = config.subtitle.clone();
                agent.avatar = config.avatar.clone();
                agent.location = "陪伴".into();
                agent.role = if config.configured {
                    "通过它自己的服务对话，人格、记忆与工具都在那边".into()
                } else {
                    "还没有接入：在「成员与服务」里配置你的陪伴".into()
                };
            }
            agent
        })
        .collect()
}

#[tauri::command]
fn list_conversations(
    state: State<'_, AppState>,
    search: String,
    archived: bool,
) -> Result<Vec<Conversation>, String> {
    commands::chat::list_conversations(&state.core, &search, archived)
}
#[tauri::command]
fn set_conversation_order(state: State<'_, AppState>, ids: Vec<String>) -> Result<(), String> {
    with_store(&state, |store| store.set_conversation_order(&ids))
}
#[tauri::command]
fn get_conversation(state: State<'_, AppState>, id: String) -> Result<ConversationDetail, String> {
    with_store(&state, |store| {
        store.ensure_project_agent_chats(&id)?;
        store.detail(&id)
    })
}

#[tauri::command]
fn share_project_agent_message(
    state: State<'_, AppState>,
    group_id: String,
    agent_chat_id: String,
    message_id: String,
) -> Result<project_store::TeamMessage, String> {
    with_store(&state, |store| {
        store.share_project_agent_message(&group_id, &agent_chat_id, &message_id)
    })
}
#[tauri::command]
fn remove_conversation_item(
    state: State<'_, AppState>,
    conversation_id: String,
    kind: String,
    id: String,
) -> Result<conversation_cleanup::RemovedItem, String> {
    with_store(&state, |store| {
        store.remove_conversation_item(&conversation_id, &kind, &id)
    })
}

#[tauri::command]
fn pending_chat_questions(
    state: State<'_, AppState>,
) -> Result<Vec<chat_questions::Pending>, String> {
    with_store(&state, |store| store.pending_chat_questions())
}

#[tauri::command]
fn cancel_chat_question(
    state: State<'_, AppState>,
    conversation_id: String,
    question_id: String,
) -> Result<(), String> {
    with_store(&state, |store| {
        store.cancel_chat_question(&conversation_id, &question_id)
    })
}

#[tauri::command]
fn stage_attachment(
    state: State<'_, AppState>,
    conversation_id: String,
    name: String,
    mime: String,
    data: String,
) -> Result<attachments::Attachment, String> {
    with_store(&state, |store| {
        store.stage_attachment(&conversation_id, &name, &mime, &data)
    })
}
#[tauri::command]
fn attachment_data(
    state: State<'_, AppState>,
    conversation_id: String,
    attachment_id: String,
) -> Result<String, String> {
    with_store(&state, |store| {
        store.attachment_data(&conversation_id, &attachment_id)
    })
}
#[tauri::command]
fn local_image(path: String) -> Result<String, String> {
    attachments::local_image(&path)
}
#[tauri::command]
fn reveal_file(path: String) -> Result<(), String> {
    attachments::reveal_file(&path)
}
#[tauri::command]
fn paste_clipboard_files(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<attachments::Attachment>, String> {
    with_store(&state, |store| {
        store.paste_clipboard_files(&conversation_id)
    })
}

#[tauri::command]
fn answer_chat_question(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    question_id: String,
    content: String,
) -> Result<chat_questions::Question, String> {
    let question = with_store(&state, |store| {
        store.answer_chat_question(&conversation_id, &question_id, &content)
    })?;
    if question.mode == "deferred" {
        let store = state.store.clone();
        let codex = app.state::<Arc<codex::Runtime>>().inner().clone();
        let hermes = app.state::<Arc<hermes::Runtime>>().inner().clone();
        let dsh = app.state::<Arc<dsh::Runtime>>().inner().clone();
        let claude = app.state::<Arc<claude::Runtime>>().inner().clone();
        let opencode = app.state::<opencode::Runtime>().0.clone();
        let antigravity = app.state::<antigravity::Runtime>().0.clone();
        let queued = question.clone();
        std::thread::spawn(move || {
            loop {
                let ready = {
                    let store = store.lock().unwrap();
                    let Ok(rows) = store.chat_questions(&queued.conversation_id) else {
                        return;
                    };
                    if !rows.iter().any(|row| {
                        row.id == queued.id && row.status == "answered" && row.delivery == "queued"
                    }) {
                        return;
                    }
                    store.connection.query_row("SELECT NOT EXISTS(SELECT 1 FROM runs WHERE agent_id=?1 AND status IN ('starting','running','cancelling'))",[&queued.agent_id],|row|row.get::<_,bool>(0)).unwrap_or(false)
                };
                if ready {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let message = queued.answer_message_id.as_deref().unwrap_or_default();
            let reply = format!(
                "对你刚才的问题“{}”，我的回答是：{}。请按这个实际回答继续，保留已完成工作。",
                queued.prompt,
                queued.answer.as_deref().unwrap_or_default()
            );
            let result = match queued.agent_id.as_str() {
                "codex-win" => codex
                    .send(&queued.conversation_id, message, &reply)
                    .map(|_| ()),
                "hermes-win" => hermes
                    .send(&queued.conversation_id, message, &reply)
                    .map(|_| ()),
                "dsh-win" => dsh
                    .send(&queued.conversation_id, message, &reply)
                    .map(|_| ()),
                "claude-win" => claude
                    .send(&queued.conversation_id, message, &reply)
                    .map(|_| ()),
                "opencode-win" => opencode
                    .send(&queued.conversation_id, message, &reply)
                    .map(|_| ()),
                "antigravity-win" => antigravity
                    .send(&queued.conversation_id, message, &reply)
                    .map(|_| ()),
                _ => Err("提问成员不可用".into()),
            };
            let store = store.lock().unwrap();
            match result {
                Ok(()) => {
                    let _ = store.connection.execute(
                        "UPDATE chat_questions SET delivery='sent' WHERE id=?1",
                        [&queued.id],
                    );
                }
                Err(_) => {
                    let _=store.connection.execute("UPDATE chat_questions SET status='pending',delivery='awaiting',error='回答未能送达，请连接成员或等待当前任务完成后重试' WHERE id=?1 AND delivery='queued'",[&queued.id]);
                }
            }
        });
    }
    Ok(question)
}
/// 问答面板：项目群里主脑挂的问题（没答的全部，加最近答过的）。
#[tauri::command]
async fn project_inquiries(state: State<'_, AppState>, conversation_id: String) -> Result<Vec<project_inquiries::Inquiry>, String> {
    with_store(&state, |store| store.project_inquiries(&conversation_id))
}
#[tauri::command]
fn answer_project_inquiry(
    state: State<'_, AppState>,
    conversation_id: String,
    inquiry_id: String,
    answer: String,
) -> Result<project_inquiries::Inquiry, String> {
    with_store(&state, |store| store.answer_inquiry(&conversation_id, &inquiry_id, &answer))
}
#[tauri::command]
async fn brain_live_jobs(state: State<'_, AppState>, conversation_id: String) -> Result<i64, String> {
    with_store(&state, |store| store.brain_live_jobs(&conversation_id))
}
#[tauri::command]
async fn brain_overview(state: State<'_, AppState>, conversation_id: String) -> Result<project_brain::BrainOverview, String> {
    with_store(&state, |store| store.brain_overview(&conversation_id))
}
#[tauri::command]
fn stop_brain_job(app: tauri::AppHandle, state: State<'_, AppState>, conversation_id: String, job_id: String) -> Result<(), String> {
    let _ = app;
    commands::chat::stop_brain_job(&state.core, &conversation_id, &job_id)
}
/// 用户在派活页停掉一件项目之间的需求（发起方、做事方都能停）。
#[tauri::command]
fn cancel_project_request(app: tauri::AppHandle, state: State<'_, AppState>, conversation_id: String, request_id: String) -> Result<(), String> {
    with_store(&state, |store| project_requests::cancel_by_user(&store.connection, &conversation_id, &request_id))?;
    app.state::<Arc<events::EventBus>>().emit("brain-state", &conversation_id);
    Ok(())
}
/// 用户在派活页删东西（kind 见 Store::remove_brain_items），不叫醒主脑。
#[tauri::command]
fn remove_brain_items(app: tauri::AppHandle, state: State<'_, AppState>, conversation_id: String, kind: String, ids: Vec<String>) -> Result<(), String> {
    with_store(&state, |store| store.remove_brain_items(&conversation_id, &kind, &ids))?;
    app.state::<Arc<events::EventBus>>().emit("brain-state", &conversation_id);
    Ok(())
}
/// 用户在派活页对主脑挂的待机：pause / resume / run（现在跑一次）/ remove。
#[tauri::command]
fn brain_watch_action(app: tauri::AppHandle, state: State<'_, AppState>, conversation_id: String, watch_id: String, action: String) -> Result<(), String> {
    with_store(&state, |store| brain_watch::user_action(&store.connection, &conversation_id, &watch_id, &action))?;
    app.state::<Arc<events::EventBus>>().emit("brain-state", &conversation_id);
    Ok(())
}
#[tauri::command]
fn create_conversation(
    state: State<'_, AppState>,
    title: String,
    kind: String,
    members: Vec<String>,
) -> Result<Conversation, String> {
    with_store(&state, |store| store.create(&title, &kind, &members))
}
#[tauri::command]
fn rename_conversation(
    state: State<'_, AppState>,
    id: String,
    title: String,
) -> Result<Conversation, String> {
    with_store(&state, |store| store.rename(&id, &title))
}
#[tauri::command]
fn archive_conversation(
    albion: State<'_, albion::Runtime>,
    dsh: State<'_, Arc<dsh::Runtime>>,
    claude: State<'_, Arc<claude::Runtime>>,
    runtime: State<'_, Arc<codex::Runtime>>,
    hermes: State<'_, Arc<hermes::Runtime>>,
    opencode: State<'_, opencode::Runtime>,
    antigravity: State<'_, antigravity::Runtime>,
    id: String,
    archived: bool,
) -> Result<Conversation, String> {
    albion.0.guard(&id, || {
        dsh.guard(&id, || {
            claude.guard(&id, || {
                hermes.guard(&id, || {
                    opencode.0.guard(&id, || antigravity.0.guard(&id, || runtime.mutate(&id, |store| store.archive(&id, archived))))
                })
            })
        })
    })
}
#[tauri::command]
fn delete_conversation(
    albion: State<'_, albion::Runtime>,
    dsh: State<'_, Arc<dsh::Runtime>>,
    claude: State<'_, Arc<claude::Runtime>>,
    runtime: State<'_, Arc<codex::Runtime>>,
    hermes: State<'_, Arc<hermes::Runtime>>,
    opencode: State<'_, opencode::Runtime>,
    antigravity: State<'_, antigravity::Runtime>,
    id: String,
) -> Result<(), String> {
    albion.0.guard(&id, || {
        dsh.guard(&id, || {
            claude.guard(&id, || {
                hermes.guard(&id, || opencode.0.guard(&id, || antigravity.0.guard(&id, || runtime.mutate(&id, |store| store.delete(&id)))))
            })
        })
    })
}
#[tauri::command]
fn update_group_members(
    albion: State<'_, albion::Runtime>,
    dsh: State<'_, Arc<dsh::Runtime>>,
    claude: State<'_, Arc<claude::Runtime>>,
    runtime: State<'_, Arc<codex::Runtime>>,
    hermes: State<'_, Arc<hermes::Runtime>>,
    opencode: State<'_, opencode::Runtime>,
    antigravity: State<'_, antigravity::Runtime>,
    id: String,
    members: Vec<String>,
) -> Result<Conversation, String> {
    albion.0.guard(&id, || {
        dsh.guard(&id, || {
            claude.guard(&id, || {
                hermes.guard(&id, || {
                    opencode.0.guard(&id, || antigravity.0.guard(&id, || runtime.mutate(&id, |store| store.replace_members(&id, &members))))
                })
            })
        })
    })
}
#[tauri::command]
fn save_local_message(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<Message, String> {
    with_store(&state, |store| {
        store.save_message(&conversation_id, &message_id, &content)
    })
}

#[tauri::command]
fn app_info(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<commands::desktop::AppInfo, String> {
    let _ = app;
    commands::desktop::app_info(&state.core)
}

/// 只读列出某个成员自己的历史会话（各家原生实现）。
///
/// async：底层是阻塞式 RPC（最长 20s），放在 async 命令里跑在工作线程上，
/// 不会卡住界面；一次点击换一个工作线程，代价可接受。
#[tauri::command]
async fn open_agent_client(agent_id: String) -> Result<String, String> {
    // 起客户端可能要等（DSH 网页端要等服务打印地址），放阻塞线程里别卡住界面。
    tauri::async_runtime::spawn_blocking(move || clients::open(&agent_id))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn native_sessions(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    agent_id: String,
    conversation_id: Option<String>,
) -> Result<Vec<codex::NativeSession>, String> {
    let mut sessions = match agent_id.as_str() {
        "codex-win" => app.state::<Arc<codex::Runtime>>().list_sessions()?,
        "dsh-win" => app.state::<Arc<dsh::Runtime>>().list_sessions()?,
        "claude-win" => app.state::<Arc<claude::Runtime>>().list_sessions()?,
        "hermes-win" => app.state::<Arc<hermes::Runtime>>().list_sessions()?,
        "opencode-win" => app.state::<opencode::Runtime>().0.list_sessions()?,
        // 桥不列 agy 的历史对话（存在 agy 自己的 .db 里，没有公开格式）。
        "antigravity-win" => Vec::new(),
        "albion-wsl" => app.state::<albion::Runtime>().0.list_sessions()?,
        _ => return Err("成员不存在".into()),
    };
    // 标出占用情况与当前绑定，界面据此决定能不能点「接入」。
    with_store(&state, |store| {
        let owners = store.native_session_owners(&agent_id)?;
        let bound = conversation_id
            .as_deref()
            .and_then(|id| store.detail(id).ok())
            .and_then(|detail| {
                detail
                    .sessions
                    .into_iter()
                    .find(|session| session.agent_id == agent_id)
            })
            .and_then(|session| session.native_session_id);
        for session in &mut sessions {
            session.occupied_by = owners.get(&session.id).cloned();
            session.current = bound.as_deref() == Some(session.id.as_str());
        }
        Ok(sessions)
    })
}

/// 把选中的原生会话接进这个同席会话：之后这个成员的消息就续在那个原生会话里。
#[tauri::command]
fn attach_native_session(
    state: State<'_, AppState>,
    conversation_id: String,
    agent_id: String,
    native_session_id: String,
    native_cwd: Option<String>,
    title: Option<String>,
) -> Result<store::ConversationDetail, String> {
    with_store(&state, |store| {
        store.attach_native_session(
            &conversation_id,
            &agent_id,
            &native_session_id,
            native_cwd.as_deref(),
        )?;
        // 接入后沿用原生会话原本的名称（去掉换行、截到 80 字）；名称不可用时保留原名。
        if let Some(title) = title {
            let title: String = title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            if !title.is_empty() {
                store.rename(&conversation_id, &title)?;
            }
        }
        store.detail(&conversation_id)
    })
}

/// 没装 WebView2 运行时（老的 Win10、精简系统）窗口根本建不起来，进程会静默退出：
/// 先弹个框说明原因，点「是」打开微软的下载页。
#[cfg(windows)]
fn webview2_missing() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO};
    if tauri::webview_version().is_ok() {
        return false;
    }
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = wide("同席需要 Microsoft Edge WebView2 运行时，这台电脑上还没有安装。

点「是」打开微软官方下载页（选 Evergreen Bootstrapper），装好后重新打开同席。");
    let title = wide("同席");
    if unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING) } == IDYES {
        let _ = std::process::Command::new("explorer.exe").arg("https://developer.microsoft.com/microsoft-edge/webview2/").spawn();
    }
    true
}

fn main() {
    #[cfg(windows)]
    if webview2_missing() {
        return;
    }
    // 不把启动同席那个环境里的 OpenViking 身份（例如从 Claude Code 里重启同席时继承的
    // OPENVIKING_API_KEY）传给成员：Codex 等插件以环境变量为先，会把记忆写成那个 agent。
    // 各成员只读自己的 ovcli.conf 配置。
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("OPENVIKING_")
        {
            std::env::remove_var(name);
        }
    }
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == "--project-chat-tools") {
        let result = if args.len() == 4 {
            project_tools::serve_project_chat(
                std::path::Path::new(&args[2]),
                &args[3].to_string_lossy(),
            )
        } else {
            Err("项目 Agent 私聊工具启动参数无效".into())
        };
        if result.is_err() {
            std::process::exit(1);
        }
        return;
    }
    // 全局快捷键 Ctrl+Shift+H：和托盘、HUD 自己的退出按钮共用 shell.set_hud_enabled 这一对路径。
    let hud_shortcut = tauri_shell::hud_shortcut();
    let shortcut_plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(move |app, shortcut, event| {
            if shortcut != &hud_shortcut
                || event.state() != tauri_plugin_global_shortcut::ShortcutState::Pressed
            {
                return;
            }
            let app = app.clone();
            // 处理器跑在事件循环线程上：建/收窗口必须派发到别处做，别在这里同步调用。
            tauri::async_runtime::spawn(async move {
                if let Some(core) = app.try_state::<Arc<core::Core>>() {
                    let enabled = app.get_webview_window("hud").is_none();
                    let _ = core.shell.set_hud_enabled(enabled);
                }
            });
        })
        .build();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tauri_shell::focus_main_window(app);
        }))
        .plugin(shortcut_plugin)
        .setup(|app| {
            let directory = match std::env::var_os("AGENT_HUB_DATA_DIR") {
                Some(value) => {
                    let path = std::path::PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err("AGENT_HUB_DATA_DIR must be absolute".into());
                    }
                    path
                }
                None => app.path().app_local_data_dir()?,
            };
            let events = events::EventBus::new();
            let event_subscription = events.subscribe();
            let shell = tauri_shell::TauriShell::new(
                app.handle().clone(),
                events.clone(),
                directory.clone(),
            );
            let core = core::Core::boot(directory.clone(), events, shell)
                .map_err(std::io::Error::other)?;
            app.manage(core.clone());
            // 双轨镜像：旧命令与网关仍按原类型从 app.state::<T>() 取用，全部指向 core 内部的同一份 Arc。
            app.manage(core.events.clone());
            app.manage(core.codex.clone());
            app.manage(core.hermes.clone());
            app.manage(core.dsh.clone());
            app.manage(core.claude.clone());
            app.manage(albion::Runtime(core.albion.clone()));
            app.manage(opencode::Runtime(core.opencode.clone()));
            app.manage(antigravity::Runtime(core.antigravity.clone()));
            app.manage(core.discussion.clone());
            app.manage(core.courier.clone());
            app.manage((*core.maintenance).clone());
            app.manage(AppState {
                store: core.store.clone(),
                core: core.clone(),
                directory: core.directory.clone(),
            });
            // 热键被别的程序占用只记日志，不让应用起不来；能注册时行为和以前一致。
            {
                use tauri_plugin_global_shortcut::GlobalShortcutExt;
                if let Err(error) = app.global_shortcut().register(tauri_shell::hud_shortcut()) {
                    eprintln!("注册 HUD 快捷键失败（可能被占用）：{error}");
                }
            }
            remote_gateway::init(app.handle())?;
            {
                let app = app.handle().clone();
                std::thread::spawn(move || {
                    use tauri::Emitter;
                    while let Ok(event) = event_subscription.recv() {
                        let _ = app.emit_str(event.name, event.payload.to_string());
                    }
                });
            }
            restore_cli_handoffs(app.handle());
            // 最小化收进托盘（销毁窗口还内存）；关闭按钮直接退出程序（走 app.exit，RunEvent::Exit 的清理照常执行）。
            tauri_shell::build_main_window(app.handle(), &directory)?;
            let menu = tauri::menu::MenuBuilder::new(app)
                .item(&tauri::menu::MenuItem::with_id(
                    app,
                    "show",
                    "显示主窗口",
                    true,
                    None::<&str>,
                )?)
                .item(&tauri::menu::MenuItem::with_id(
                    app,
                    "quit",
                    "退出",
                    true,
                    None::<&str>,
                )?)
                .build()?;
            let mut tray = tauri::tray::TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("同席 · Agent Hub")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    // 托盘唤回主窗口时，如果 HUD 还开着就一并收掉（保持「只有一个面」）。
                    "show" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(core) = app.try_state::<Arc<core::Core>>() {
                                let _ = core.shell.set_hud_enabled(false);
                            } else {
                                tauri_shell::focus_main_window(&app);
                            }
                        });
                    }
                    "quit" => quit(app),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        tauri_shell::focus_main_window(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray = tray.icon(icon);
            }
            tray.build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            brain_wrap_up,
            list_agents,
            list_conversations,
            set_conversation_order,
            get_conversation,
            create_conversation,
            rename_conversation,
            archive_conversation,
            delete_conversation,
            remove_conversation_item,
            pending_chat_questions,
            answer_chat_question,
            cancel_chat_question,
            stage_attachment,
            attachment_data,
            local_image,
            reveal_file,
            paste_clipboard_files,
            project_inquiries,
            answer_project_inquiry,
            brain_overview,
            brain_live_jobs,
            stop_brain_job,
            cancel_project_request,
            remove_brain_items,
            brain_watch_action,
            update_group_members,
            save_local_message,
            app_info,
            codex_status,
            connect_codex,
            disconnect_codex,
            send_codex_message,
            cancel_codex_run,
            hermes_status,
            connect_hermes,
            disconnect_hermes,
            send_hermes_message,
            cancel_hermes_run,
            set_session_settings,
            dsh_status,
            connect_dsh,
            disconnect_dsh,
            send_dsh_message,
            cancel_dsh_run,
            claude_status,
            connect_claude,
            disconnect_claude,
            send_claude_message,
            steer_agent_message,
            open_in_cli,
            set_agent_default_model,
            hermes_profiles,
            set_hermes_profile,
            set_session_profile,
            default_workspace,
            set_default_workspace,
            set_session_cwd,
            reclaim_cli_session,
            cli_handoffs,
            cancel_claude_run,
            albion::albion_status,
            albion::connect_albion,
            albion::disconnect_albion,
            albion::send_albion_message,
            albion::cancel_albion_run,
            updater::check_app_update,
            diagnostics::export_diagnostics,
            updater::apply_app_update,
            opencode::opencode_status,
            opencode::connect_opencode,
            opencode::disconnect_opencode,
            opencode::send_opencode_message,
            opencode::cancel_opencode_run,
            antigravity::antigravity_status,
            antigravity::connect_antigravity,
            antigravity::disconnect_antigravity,
            antigravity::send_antigravity_message,
            antigravity::cancel_antigravity_run,
            discussion::discussion_status,
            discussion::start_discussion,
            discussion::cancel_discussion,
            projects::list_projects,
            projects::register_project,
            projects::bind_project,
            projects::set_project_coordinator,
            projects::set_project_grants,
            projects::set_project_spend_cap,
            projects::set_project_permission,
            projects::set_project_accept,
            project_sessions::project_session_bindings,
            project_sessions::bind_project_sessions,
            project_sessions::add_project_seat,
            agent_setup::scan_agents,
            companion::companion_config,
            companion::save_companion,
            companion::test_companion,
            backgrounds::list_backgrounds,
            backgrounds::background_image,
            backgrounds::add_background,
            backgrounds::set_background_mode,
            backgrounds::set_background_focus,
            folder_picker::pick_folder,
            backgrounds::remove_background,
            agent_setup::install_agent,
            agent_setup::setup_agent,
            project_sessions::remove_project_seat,
            project_sessions::rename_project_seat,
            project_sessions::rename_agent,
            project_sessions::leader_name,
            avatars::set_agent_avatar,
            avatars::own_avatars,
            avatars::set_own_avatar,
            projects::set_project_summary,
            projects::release_project,
            services::service_inventory,
            services::check_service_update,
            services::prepare_service_update,
            services::restart_service,
            services::refresh_models,
            services::update_service,
            services::service_update_status,
            services::apply_service_update,
            services::rollback_service_update,
            set_hud_enabled,
            set_hud_bounds,
            native_sessions,
            open_agent_client,
            attach_native_session,
            share_project_agent_message,
            remote_gateway::remote_gateway_status,
            remote_gateway::set_remote_gateway,
            remote_gateway::reset_remote_gateway_token
        ])
        .build(tauri::generate_context!())
        .expect("Agent Hub failed to start")
        .run(|app, event| {
            // 主窗口收进托盘时被销毁，窗口全没了也别退出；app.exit 带退出码，照常退。
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &event {
                api.prevent_exit();
            }
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(core) = app.try_state::<Arc<core::Core>>() {
                    core.shutdown();
                }
            }
        });
}
