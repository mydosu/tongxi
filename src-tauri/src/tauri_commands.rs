//! Tauri IPC 薄壳命令层：全部 133 个 `#[tauri::command]` 统一在此注册并转发给 `commands::*`。
//!
//! 约束：函数名、业务参数名与参数类型全部冻结，阻塞命令走 `async fn` + `spawn_blocking`。

use tongxi_core::codex::RuntimeSnapshot;
use tongxi_core::core::Core;
use tongxi_core::store::{Agent, Conversation, ConversationDetail, Message, RunRecord};
use tongxi_core::{commands, remote_gateway};
use std::collections::BTreeMap;
use std::sync::Arc;
use tauri::State;

macro_rules! blocking {
    ($core:expr, $err:literal, |$c:ident| $body:expr) => {{
        let $c = $core.inner().clone();
        tauri::async_runtime::spawn_blocking(move || $body)
            .await
            .map_err(|_| $err.to_string())?
    }};
    ($err:literal, $body:expr) => {{
        tauri::async_runtime::spawn_blocking(move || $body)
            .await
            .map_err(|_| $err.to_string())?
    }};
}

// ── 桌面壳层、外观、陪伴、扫描、诊断、更新、网关（24 条）──

#[tauri::command]
pub fn app_info(core: State<'_, Arc<Core>>) -> Result<commands::desktop::AppInfo, String> {
    commands::desktop::app_info(&core)
}

#[tauri::command]
pub async fn set_hud_enabled(core: State<'_, Arc<Core>>, enabled: bool) -> Result<bool, String> {
    blocking!(core, "设置 HUD 状态异常", |c| {
        commands::desktop::set_hud_enabled(&c, enabled)
    })
}

#[tauri::command]
pub fn list_backgrounds(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<tongxi_core::backgrounds::Background>, String> {
    commands::desktop::list_backgrounds(&core)
}

#[tauri::command]
pub fn background_image(core: State<'_, Arc<Core>>, id: String) -> Result<String, String> {
    commands::desktop::background_image(&core, &id)
}

#[tauri::command]
pub fn add_background(
    core: State<'_, Arc<Core>>,
    name: String,
    mode: String,
    image: String,
    thumb: String,
) -> Result<String, String> {
    commands::desktop::add_background(&core, &name, &mode, &image, &thumb)
}

#[tauri::command]
pub fn set_background_mode(
    core: State<'_, Arc<Core>>,
    id: String,
    mode: String,
) -> Result<(), String> {
    commands::desktop::set_background_mode(&core, &id, &mode)
}

#[tauri::command]
pub fn set_background_focus(
    core: State<'_, Arc<Core>>,
    id: String,
    focus: Option<f64>,
) -> Result<(), String> {
    commands::desktop::set_background_focus(&core, &id, focus)
}

#[tauri::command]
pub fn remove_background(core: State<'_, Arc<Core>>, id: String) -> Result<(), String> {
    commands::desktop::remove_background(&core, &id)
}

#[tauri::command]
pub fn own_avatars(core: State<'_, Arc<Core>>) -> Result<tongxi_core::avatars::OwnAvatars, String> {
    commands::desktop::own_avatars(&core)
}

#[tauri::command]
pub fn set_own_avatar(
    core: State<'_, Arc<Core>>,
    conversation_id: Option<String>,
    avatar: Option<String>,
) -> Result<(), String> {
    commands::desktop::set_own_avatar(&core, conversation_id.as_deref(), avatar.as_deref())
}

#[tauri::command]
pub fn set_agent_avatar(
    core: State<'_, Arc<Core>>,
    agent_id: String,
    avatar: Option<String>,
) -> Result<(), String> {
    commands::desktop::set_agent_avatar(&core, &agent_id, avatar.as_deref())
}

#[tauri::command]
pub fn companion_config(
    core: State<'_, Arc<Core>>,
) -> Result<tongxi_core::companion::CompanionView, String> {
    commands::desktop::companion_config(&core)
}

#[tauri::command]
pub fn save_companion(
    core: State<'_, Arc<Core>>,
    config: tongxi_core::companion::CompanionInput,
) -> Result<tongxi_core::companion::CompanionView, String> {
    commands::desktop::save_companion(&core, config)
}

#[tauri::command]
pub async fn test_companion(
    core: State<'_, Arc<Core>>,
    config: tongxi_core::companion::CompanionInput,
) -> Result<Vec<String>, String> {
    blocking!(core, "测试陪伴连接异常", |c| {
        commands::desktop::test_companion(&c, config)
    })
}

#[tauri::command(async)]
pub fn scan_agents(core: State<'_, Arc<Core>>) -> Vec<tongxi_core::agent_setup::AgentEnv> {
    commands::desktop::scan_agents(&core)
}

#[tauri::command]
pub fn install_agent(agent_id: String) -> Result<String, String> {
    commands::desktop::install_agent(&agent_id)
}

#[tauri::command]
pub fn setup_agent(agent_id: String) -> Result<String, String> {
    commands::desktop::setup_agent(&agent_id)
}

#[tauri::command]
pub async fn check_app_update() -> Result<Option<tongxi_core::updater::Update>, String> {
    blocking!("检查更新异常", commands::desktop::check_app_update())
}

#[tauri::command]
pub async fn apply_app_update(
    core: State<'_, Arc<Core>>,
    update: tongxi_core::updater::Update,
) -> Result<(), String> {
    blocking!(core, "更新任务异常", |c| {
        commands::desktop::apply_app_update(&c, update)
    })
}

#[tauri::command]
pub async fn export_diagnostics(core: State<'_, Arc<Core>>) -> Result<String, String> {
    blocking!(core, "导出诊断异常", |c| {
        commands::desktop::export_diagnostics(&c)
    })
}

#[tauri::command]
pub async fn pick_folder(
    core: State<'_, Arc<Core>>,
    title: String,
    start: Option<String>,
) -> Result<Option<String>, String> {
    blocking!(core, "选择文件夹异常", |c| {
        commands::desktop::pick_folder(&c, &title, start.as_deref())
    })
}

#[tauri::command]
pub fn remote_gateway_status(core: State<'_, Arc<Core>>) -> remote_gateway::GatewayStatus {
    commands::desktop::remote_gateway_status(&core).unwrap_or_else(|error| {
        remote_gateway::GatewayStatus {
            enabled: false,
            running: false,
            address: None,
            url: None,
            error: Some(error),
        }
    })
}

#[tauri::command]
pub fn set_remote_gateway(
    core: State<'_, Arc<Core>>,
    enabled: bool,
) -> Result<remote_gateway::GatewayStatus, String> {
    commands::desktop::set_remote_gateway(&core, enabled)
}

#[tauri::command]
pub fn reset_remote_gateway_token(
    core: State<'_, Arc<Core>>,
) -> Result<remote_gateway::GatewayStatus, String> {
    commands::desktop::reset_remote_gateway_token(&core)
}

// ── 项目目录、席位、绑定与多轮讨论（20 条）──

#[tauri::command]
pub fn list_projects(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<tongxi_core::project_store::Project>, String> {
    commands::projects::list_projects(&core)
}

#[tauri::command]
pub fn register_project(
    core: State<'_, Arc<Core>>,
    name: String,
    root: String,
) -> Result<tongxi_core::project_store::Project, String> {
    commands::projects::register_project(&core, &name, &root)
}

#[tauri::command]
pub fn bind_project(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    project_id: Option<String>,
) -> Result<(), String> {
    commands::projects::bind_project(&core, &conversation_id, project_id.as_deref())
}

#[tauri::command]
pub fn release_project(
    core: State<'_, Arc<Core>>,
    project_id: String,
) -> Result<Vec<tongxi_core::project_store::Project>, String> {
    commands::projects::release_project(&core, &project_id)
}

#[tauri::command]
pub fn set_project_summary(
    core: State<'_, Arc<Core>>,
    project_id: String,
    enabled: bool,
) -> Result<tongxi_core::project_store::Project, String> {
    commands::projects::set_project_summary(&core, &project_id, enabled)
}

#[tauri::command]
pub fn set_project_coordinator(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    coordinator: tongxi_core::project_store::RoleChoice,
) -> Result<ConversationDetail, String> {
    commands::projects::set_project_coordinator(&core, &conversation_id, &coordinator)
}

#[tauri::command]
pub fn set_project_permission(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    tier: String,
) -> Result<ConversationDetail, String> {
    commands::projects::set_project_permission(&core, &conversation_id, &tier)
}

#[tauri::command]
pub fn set_project_accept(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    mode: String,
) -> Result<ConversationDetail, String> {
    commands::projects::set_project_accept(&core, &conversation_id, &mode)
}

#[tauri::command]
pub fn set_project_spend_cap(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    caps: BTreeMap<String, f64>,
) -> Result<ConversationDetail, String> {
    commands::projects::set_project_spend_cap(&core, &conversation_id, caps)
}

#[tauri::command]
pub fn set_project_grants(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    grants: String,
) -> Result<ConversationDetail, String> {
    commands::projects::set_project_grants(&core, &conversation_id, &grants)
}

#[tauri::command]
pub fn project_session_bindings(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<Vec<tongxi_core::project_sessions::SessionBinding>, String> {
    commands::projects::project_session_bindings(&core, &conversation_id)
}

#[tauri::command]
pub fn add_project_seat(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    agent_id: String,
    label: Option<String>,
) -> Result<String, String> {
    commands::projects::add_project_seat(&core, &conversation_id, &agent_id, label.as_deref())
}

#[tauri::command]
pub fn remove_project_seat(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    seat_id: String,
) -> Result<ConversationDetail, String> {
    commands::projects::remove_project_seat(&core, &conversation_id, &seat_id)
}

#[tauri::command]
pub fn leader_name(
    core: State<'_, Arc<Core>>,
    name: Option<String>,
) -> Result<String, String> {
    commands::projects::leader_name(&core, name.as_deref())
}

#[tauri::command]
pub fn rename_agent(
    core: State<'_, Arc<Core>>,
    agent_id: String,
    name: String,
) -> Result<String, String> {
    commands::projects::rename_agent(&core, &agent_id, &name)
}

#[tauri::command]
pub fn rename_project_seat(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    seat_id: String,
    label: String,
) -> Result<String, String> {
    commands::projects::rename_project_seat(&core, &conversation_id, &seat_id, &label)
}

#[tauri::command]
pub fn bind_project_sessions(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    bindings: Vec<tongxi_core::project_sessions::BindingChoice>,
) -> Result<Vec<tongxi_core::project_sessions::SessionBinding>, String> {
    commands::projects::bind_project_sessions(&core, &conversation_id, &bindings)
}

#[tauri::command]
pub fn discussion_status(
    core: State<'_, Arc<Core>>,
) -> Result<Option<tongxi_core::group_store::Discussion>, String> {
    commands::projects::discussion_status(&core)
}

#[tauri::command]
pub fn start_discussion(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
    participants: Vec<String>,
    rounds: u32,
) -> Result<tongxi_core::group_store::Discussion, String> {
    commands::projects::start_discussion(
        &core,
        &conversation_id,
        &message_id,
        &content,
        &participants,
        rounds,
    )
}

#[tauri::command]
pub async fn cancel_discussion(
    core: State<'_, Arc<Core>>,
    id: String,
) -> Result<tongxi_core::group_store::Discussion, String> {
    blocking!(core, "停止讨论任务异常", |c| {
        commands::projects::cancel_discussion(&c, &id)
    })
}

// ── 服务更新与 Albion / OpenCode / Antigravity 运行时（24 条）──

#[tauri::command]
pub fn service_inventory(core: State<'_, Arc<Core>>) -> Vec<tongxi_core::services::ServiceInfo> {
    commands::services::service_inventory(&core)
}

#[tauri::command]
pub async fn check_service_update(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<tongxi_core::services::CheckResult, String> {
    blocking!(core, "检查任务未正常完成，请重试", |c| {
        commands::services::check_service_update(&c, &service_id)
    })
}

#[tauri::command]
pub async fn prepare_service_update(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<tongxi_core::services::PlanResult, String> {
    blocking!(core, "准备任务未正常完成，请重试", |c| {
        commands::services::prepare_service_update(&c, &service_id)
    })
}

#[tauri::command]
pub async fn service_update_status(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<tongxi_core::services::UpdateStatus, String> {
    blocking!(core, "读取更新状态异常", |c| {
        commands::services::service_update_status(&c, &service_id)
    })
}

#[tauri::command]
pub async fn restart_service(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "重启任务未正常完成，请重试", |c| {
        commands::services::restart_service(&c, &service_id)
    })
}

#[tauri::command]
pub async fn refresh_models(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "刷新模型的任务未正常完成，请重试", |c| {
        commands::services::refresh_models(&c, &service_id)
    })
}

#[tauri::command]
pub async fn update_service(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "更新任务未正常完成，请重试", |c| {
        commands::services::update_service(&c, &service_id)
    })
}

#[tauri::command]
pub async fn apply_service_update(
    core: State<'_, Arc<Core>>,
    service_id: String,
    plan_id: String,
) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "更新任务未正常完成，请重试", |c| {
        commands::services::apply_service_update(&c, &service_id, &plan_id)
    })
}

#[tauri::command]
pub async fn rollback_service_update(
    core: State<'_, Arc<Core>>,
    service_id: String,
) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "回滚任务未正常完成，请重试", |c| {
        commands::services::rollback_service_update(&c, &service_id)
    })
}

#[tauri::command]
pub fn albion_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::services::albion_status(&core)
}

#[tauri::command]
pub async fn connect_albion(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "阿尔比恩连接任务异常", |c| {
        commands::services::connect_albion(&c)
    })
}

#[tauri::command]
pub async fn disconnect_albion(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "阿尔比恩停止任务异常", |c| {
        commands::services::disconnect_albion(&c)
    })
}

#[tauri::command]
pub fn send_albion_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::services::send_albion_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub fn cancel_albion_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    commands::services::cancel_albion_run(&core, &conversation_id)
}

#[tauri::command]
pub fn opencode_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::services::opencode_status(&core)
}

#[tauri::command]
pub async fn connect_opencode(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "OpenCode 连接任务异常", |c| {
        commands::services::connect_opencode(&c)
    })
}

#[tauri::command]
pub async fn disconnect_opencode(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "OpenCode 停止任务异常", |c| {
        commands::services::disconnect_opencode(&c)
    })
}

#[tauri::command]
pub fn send_opencode_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::services::send_opencode_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub fn cancel_opencode_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    commands::services::cancel_opencode_run(&core, &conversation_id)
}

#[tauri::command]
pub fn antigravity_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::services::antigravity_status(&core)
}

#[tauri::command]
pub async fn connect_antigravity(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "Antigravity 连接任务异常", |c| {
        commands::services::connect_antigravity(&c)
    })
}

#[tauri::command]
pub async fn disconnect_antigravity(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "Antigravity 停止任务异常", |c| {
        commands::services::disconnect_antigravity(&c)
    })
}

#[tauri::command]
pub fn send_antigravity_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::services::send_antigravity_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub fn cancel_antigravity_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    commands::services::cancel_antigravity_run(&core, &conversation_id)
}

// ── 成员运行时控制、CLI 移交与会话级配置（34 条）──

#[tauri::command]
pub async fn set_hud_bounds(
    core: State<'_, Arc<Core>>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<bool, String> {
    blocking!(core, "设置 HUD 坐标异常", |c| {
        commands::runtimes::set_hud_bounds(&c, x, y, width, height)
    })
}

#[tauri::command]
pub fn codex_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::runtimes::codex_status(&core)
}

#[tauri::command]
pub async fn connect_codex(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "连接任务异常", |c| {
        commands::runtimes::connect_codex(&c)
    })
}

#[tauri::command]
pub async fn disconnect_codex(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "停止任务异常", |c| {
        commands::runtimes::disconnect_codex(&c)
    })
}

#[tauri::command]
pub fn send_codex_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::runtimes::send_codex_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub async fn cancel_codex_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "取消任务异常", |c| {
        commands::runtimes::cancel_codex_run(&c, &conversation_id)
    })
}

#[tauri::command]
pub fn dsh_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::runtimes::dsh_status(&core)
}

#[tauri::command]
pub async fn connect_dsh(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "DSH 连接任务异常", |c| {
        commands::runtimes::connect_dsh(&c)
    })
}

#[tauri::command]
pub async fn disconnect_dsh(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "DSH 停止任务异常", |c| {
        commands::runtimes::disconnect_dsh(&c)
    })
}

#[tauri::command]
pub fn send_dsh_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::runtimes::send_dsh_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub fn cancel_dsh_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    commands::runtimes::cancel_dsh_run(&core, &conversation_id)
}

#[tauri::command]
pub fn claude_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::runtimes::claude_status(&core)
}

#[tauri::command]
pub async fn connect_claude(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "Claude 连接任务异常", |c| {
        commands::runtimes::connect_claude(&c)
    })
}

#[tauri::command]
pub async fn disconnect_claude(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "Claude 停止任务异常", |c| {
        commands::runtimes::disconnect_claude(&c)
    })
}

#[tauri::command]
pub fn send_claude_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::runtimes::send_claude_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub fn cancel_claude_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    commands::runtimes::cancel_claude_run(&core, &conversation_id)
}

#[tauri::command]
pub fn brain_wrap_up(core: State<'_, Arc<Core>>, conversation_id: String) -> bool {
    commands::runtimes::brain_wrap_up(&core, &conversation_id)
}

#[tauri::command]
pub fn hermes_status(core: State<'_, Arc<Core>>) -> RuntimeSnapshot {
    commands::runtimes::hermes_status(&core)
}

#[tauri::command]
pub async fn connect_hermes(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "Hermes 连接任务异常", |c| {
        commands::runtimes::connect_hermes(&c)
    })
}

#[tauri::command]
pub async fn disconnect_hermes(core: State<'_, Arc<Core>>) -> Result<RuntimeSnapshot, String> {
    blocking!(core, "Hermes 停止任务异常", |c| {
        commands::runtimes::disconnect_hermes(&c)
    })
}

#[tauri::command]
pub fn send_hermes_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    commands::runtimes::send_hermes_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub fn cancel_hermes_run(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<RuntimeSnapshot, String> {
    commands::runtimes::cancel_hermes_run(&core, &conversation_id)
}

#[tauri::command]
pub fn set_session_profile(
    core: State<'_, Arc<Core>>,
    id: String,
    agent_id: String,
    profile: Option<String>,
) -> Result<ConversationDetail, String> {
    commands::runtimes::set_session_profile(&core, &id, &agent_id, profile)
}

#[tauri::command]
pub fn set_session_settings(
    core: State<'_, Arc<Core>>,
    id: String,
    agent_id: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
) -> Result<ConversationDetail, String> {
    commands::runtimes::set_session_settings(&core, &id, &agent_id, model, reasoning_effort)
}

#[tauri::command]
pub async fn steer_agent_message(
    core: State<'_, Arc<Core>>,
    agent_id: String,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<Message, String> {
    blocking!(core, "插话异常", |c| {
        commands::runtimes::steer_agent_message(
            &c,
            &agent_id,
            &conversation_id,
            &message_id,
            &content,
        )
    })
}

#[tauri::command]
pub fn open_in_cli(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    agent_id: String,
) -> Result<(), String> {
    commands::runtimes::open_in_cli(&core, &conversation_id, &agent_id)
}

#[tauri::command]
pub fn set_agent_default_model(
    core: State<'_, Arc<Core>>,
    agent_id: String,
    model: Option<String>,
) -> Result<(), String> {
    commands::runtimes::set_agent_default_model(&core, &agent_id, model.as_deref())
}

#[tauri::command]
pub fn hermes_profiles() -> serde_json::Value {
    commands::runtimes::hermes_profiles()
}

#[tauri::command]
pub fn set_hermes_profile(
    core: State<'_, Arc<Core>>,
    profile: Option<String>,
) -> Result<(), String> {
    commands::runtimes::set_hermes_profile(&core, profile)
}

#[tauri::command]
pub fn default_workspace(core: State<'_, Arc<Core>>) -> Result<Option<String>, String> {
    commands::runtimes::default_workspace(&core)
}

#[tauri::command]
pub fn set_default_workspace(
    core: State<'_, Arc<Core>>,
    path: Option<String>,
) -> Result<(), String> {
    commands::runtimes::set_default_workspace(&core, path.as_deref())
}

#[tauri::command]
pub fn set_session_cwd(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    agent_id: String,
    cwd: Option<String>,
) -> Result<ConversationDetail, String> {
    commands::runtimes::set_session_cwd(&core, &conversation_id, &agent_id, cwd.as_deref())
}

#[tauri::command]
pub fn reclaim_cli_session(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    agent_id: String,
) -> Result<(), String> {
    commands::runtimes::reclaim_cli_session(&core, &conversation_id, &agent_id)
}

#[tauri::command]
pub fn cli_handoffs(core: State<'_, Arc<Core>>) -> Vec<serde_json::Value> {
    commands::runtimes::cli_handoffs(&core)
}

// ── 会话、消息、附件、提问与派活（31 条）──

#[tauri::command]
pub fn list_agents(core: State<'_, Arc<Core>>) -> Vec<Agent> {
    commands::chat::list_agents(&core)
}

#[tauri::command]
pub fn list_conversations(
    core: State<'_, Arc<Core>>,
    search: String,
    archived: bool,
) -> Result<Vec<Conversation>, String> {
    commands::chat::list_conversations(&core, &search, archived)
}

#[tauri::command]
pub fn set_conversation_order(
    core: State<'_, Arc<Core>>,
    ids: Vec<String>,
) -> Result<(), String> {
    commands::chat::set_conversation_order(&core, &ids)
}

#[tauri::command]
pub fn get_conversation(
    core: State<'_, Arc<Core>>,
    id: String,
) -> Result<ConversationDetail, String> {
    commands::chat::get_conversation(&core, &id)
}

#[tauri::command]
pub fn share_project_agent_message(
    core: State<'_, Arc<Core>>,
    group_id: String,
    agent_chat_id: String,
    message_id: String,
) -> Result<tongxi_core::project_store::TeamMessage, String> {
    commands::chat::share_project_agent_message(&core, &group_id, &agent_chat_id, &message_id)
}

#[tauri::command]
pub fn remove_conversation_item(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    kind: String,
    id: String,
) -> Result<tongxi_core::conversation_cleanup::RemovedItem, String> {
    commands::chat::remove_conversation_item(&core, &conversation_id, &kind, &id)
}

#[tauri::command]
pub fn pending_chat_questions(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<tongxi_core::chat_questions::Pending>, String> {
    commands::chat::pending_chat_questions(&core)
}

#[tauri::command]
pub fn cancel_chat_question(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    question_id: String,
) -> Result<(), String> {
    commands::chat::cancel_chat_question(&core, &conversation_id, &question_id)
}

#[tauri::command]
pub fn stage_attachment(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    name: String,
    mime: String,
    data: String,
) -> Result<tongxi_core::attachments::Attachment, String> {
    commands::chat::stage_attachment(&core, &conversation_id, &name, &mime, &data)
}

#[tauri::command]
pub fn attachment_data(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    attachment_id: String,
) -> Result<String, String> {
    commands::chat::attachment_data(&core, &conversation_id, &attachment_id)
}

#[tauri::command]
pub fn local_image(path: String) -> Result<String, String> {
    commands::chat::local_image(&path)
}

#[tauri::command]
pub fn reveal_file(path: String) -> Result<(), String> {
    commands::chat::reveal_file(&path)
}

#[tauri::command]
pub fn paste_clipboard_files(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<Vec<tongxi_core::attachments::Attachment>, String> {
    commands::chat::paste_clipboard_files(&core, &conversation_id)
}

#[tauri::command]
pub fn answer_chat_question(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    question_id: String,
    content: String,
) -> Result<tongxi_core::chat_questions::Question, String> {
    commands::chat::answer_chat_question(&core, &conversation_id, &question_id, &content)
}

#[tauri::command]
pub async fn project_inquiries(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<Vec<tongxi_core::project_inquiries::Inquiry>, String> {
    blocking!(core, "获取项目提问异常", |c| {
        commands::chat::project_inquiries(&c, &conversation_id)
    })
}

#[tauri::command]
pub fn answer_project_inquiry(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    inquiry_id: String,
    answer: String,
) -> Result<tongxi_core::project_inquiries::Inquiry, String> {
    commands::chat::answer_project_inquiry(&core, &conversation_id, &inquiry_id, &answer)
}

#[tauri::command]
pub async fn brain_live_jobs(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<i64, String> {
    blocking!(core, "获取活跃派活数异常", |c| {
        commands::chat::brain_live_jobs(&c, &conversation_id)
    })
}

#[tauri::command]
pub async fn brain_overview(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
) -> Result<tongxi_core::project_brain::BrainOverview, String> {
    blocking!(core, "获取主脑概览异常", |c| {
        commands::chat::brain_overview(&c, &conversation_id)
    })
}

#[tauri::command]
pub fn stop_brain_job(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    job_id: String,
) -> Result<(), String> {
    commands::chat::stop_brain_job(&core, &conversation_id, &job_id)
}

#[tauri::command]
pub fn cancel_project_request(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    request_id: String,
) -> Result<(), String> {
    commands::chat::cancel_project_request(&core, &conversation_id, &request_id)
}

#[tauri::command]
pub fn remove_brain_items(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    kind: String,
    ids: Vec<String>,
) -> Result<(), String> {
    commands::chat::remove_brain_items(&core, &conversation_id, &kind, &ids)
}

#[tauri::command]
pub fn brain_watch_action(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    watch_id: String,
    action: String,
) -> Result<(), String> {
    commands::chat::brain_watch_action(&core, &conversation_id, &watch_id, &action)
}

#[tauri::command]
pub fn create_conversation(
    core: State<'_, Arc<Core>>,
    title: String,
    kind: String,
    members: Vec<String>,
) -> Result<Conversation, String> {
    commands::chat::create_conversation(&core, &title, &kind, &members)
}

#[tauri::command]
pub fn rename_conversation(
    core: State<'_, Arc<Core>>,
    id: String,
    title: String,
) -> Result<Conversation, String> {
    commands::chat::rename_conversation(&core, &id, &title)
}

#[tauri::command]
pub fn archive_conversation(
    core: State<'_, Arc<Core>>,
    id: String,
    archived: bool,
) -> Result<Conversation, String> {
    commands::chat::archive_conversation(&core, &id, archived)
}

#[tauri::command]
pub fn delete_conversation(core: State<'_, Arc<Core>>, id: String) -> Result<(), String> {
    commands::chat::delete_conversation(&core, &id)
}

#[tauri::command]
pub fn update_group_members(
    core: State<'_, Arc<Core>>,
    id: String,
    members: Vec<String>,
) -> Result<Conversation, String> {
    commands::chat::update_group_members(&core, &id, &members)
}

#[tauri::command]
pub fn save_local_message(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<Message, String> {
    commands::chat::save_local_message(&core, &conversation_id, &message_id, &content)
}

#[tauri::command]
pub async fn open_agent_client(agent_id: String) -> Result<String, String> {
    blocking!("打开客户端异常", commands::chat::open_agent_client(&agent_id))
}

#[tauri::command]
pub async fn native_sessions(
    core: State<'_, Arc<Core>>,
    agent_id: String,
    conversation_id: Option<String>,
) -> Result<Vec<tongxi_core::codex::NativeSession>, String> {
    blocking!(core, "获取原生会话异常", |c| {
        commands::chat::native_sessions(&c, &agent_id, conversation_id.as_deref())
    })
}

#[tauri::command]
pub fn attach_native_session(
    core: State<'_, Arc<Core>>,
    conversation_id: String,
    agent_id: String,
    native_session_id: String,
    native_cwd: Option<String>,
    title: Option<String>,
) -> Result<ConversationDetail, String> {
    commands::chat::attach_native_session(
        &core,
        &conversation_id,
        &agent_id,
        &native_session_id,
        native_cwd.as_deref(),
        title.as_deref(),
    )
}
