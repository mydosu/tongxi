//! Antigravity 成员：`agy` 没有 ACP，经 antigravity_bridge.mjs 转成 ACP 后复用通用的 ACP 运行时（hermes.rs）。
use crate::codex::RuntimeSnapshot;
use crate::store::{RunRecord, Store};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{Manager, State};

pub const AGENT_ID: &str = "antigravity-win";

/// 状态身份保持 `.0`：和 Hermes 共用同一个运行时类型，按这层包装区分。
pub struct Runtime(pub Arc<crate::hermes::Runtime>);
impl Runtime {
    pub fn new(events: Arc<crate::events::EventBus>, store: Arc<Mutex<Store>>, directory: PathBuf) -> Self {
        Self(crate::hermes::Runtime::with_target(events, store, directory, crate::acp_transport::Target::Antigravity))
    }
}

#[tauri::command]
pub fn antigravity_status(runtime: State<'_, Runtime>) -> RuntimeSnapshot {
    crate::commands::services::antigravity_status_of(&runtime.0)
}
#[tauri::command]
pub async fn connect_antigravity(
    app: tauri::AppHandle,
    runtime: State<'_, Runtime>,
    lock: State<'_, crate::services::MaintenanceLock>,
) -> Result<RuntimeSnapshot, String> {
    let _ = &lock;
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    let inner = runtime.0.clone();
    // 维护租约由 commands::services 在阻塞线程里取，覆盖整个连接过程。
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::connect_antigravity_of(&core, &inner)
    })
    .await
    .map_err(|_| "Antigravity 连接任务异常".to_string())?
}
#[tauri::command]
pub async fn disconnect_antigravity(
    app: tauri::AppHandle,
    runtime: State<'_, Runtime>,
    lock: State<'_, crate::services::MaintenanceLock>,
) -> Result<RuntimeSnapshot, String> {
    let _ = &lock;
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    let inner = runtime.0.clone();
    // shutdown 标记与 stop 都在 commands::services 里，租约覆盖整个停止过程。
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::disconnect_antigravity_of(&core, &inner)
    })
    .await
    .map_err(|_| "Antigravity 停止任务异常".to_string())?
}
#[tauri::command]
pub fn send_antigravity_message(
    runtime: State<'_, Runtime>,
    conversation_id: String,
    message_id: String,
    content: String,
) -> Result<RunRecord, String> {
    crate::commands::services::send_antigravity_message_of(
        &runtime.0,
        &conversation_id,
        &message_id,
        &content,
    )
}
#[tauri::command]
pub fn cancel_antigravity_run(runtime: State<'_, Runtime>, conversation_id: String) -> Result<RuntimeSnapshot, String> {
    crate::commands::services::cancel_antigravity_run_of(&runtime.0, &conversation_id)
}
