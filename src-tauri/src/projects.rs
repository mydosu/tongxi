//! 项目：登记、绑定到群、主脑设置和长期授权。协作本身由主脑会话做（见 project_brain）。
use crate::project_store::{Project, RoleChoice};
use crate::store::ConversationDetail;
use crate::AppState;
use tauri::State;

type Result<T> = std::result::Result<T, String>;

#[tauri::command]
pub fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    crate::commands::projects::list_projects(&state.core)
}
#[tauri::command]
pub fn register_project(state: State<'_, AppState>, name: String, root: String) -> Result<Project> {
    crate::commands::projects::register_project(&state.core, &name, &root)
}
#[tauri::command]
pub fn bind_project(
    state: State<'_, AppState>,
    conversation_id: String,
    project_id: Option<String>,
) -> Result<()> {
    crate::commands::projects::bind_project(&state.core, &conversation_id, project_id.as_deref())
}
#[tauri::command]
pub fn release_project(state: State<'_, AppState>, project_id: String) -> Result<Vec<Project>> {
    crate::commands::projects::release_project(&state.core, &project_id)
}
#[tauri::command]
pub fn set_project_summary(state: State<'_, AppState>, project_id: String, enabled: bool) -> Result<Project> {
    crate::commands::projects::set_project_summary(&state.core, &project_id, enabled)
}

/// 主脑由哪位成员当、用什么模型和思考强度。
#[tauri::command]
pub fn set_project_coordinator(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    coordinator: RoleChoice,
) -> Result<ConversationDetail> {
    let _ = app;
    crate::commands::projects::set_project_coordinator(&state.core, &conversation_id, &coordinator)
}

/// 项目权限档：read 只读、write 只改工作树、full 全权；成员下一回合起按新档位跑。
#[tauri::command]
pub fn set_project_permission(state: State<'_, AppState>, conversation_id: String, tier: String) -> Result<ConversationDetail> {
    crate::commands::projects::set_project_permission(&state.core, &conversation_id, &tier)
}

/// 别的项目的主脑来提需求时怎么办：accept 直接接、ask 先问我、deny 不接。
#[tauri::command]
pub fn set_project_accept(state: State<'_, AppState>, conversation_id: String, mode: String) -> Result<ConversationDetail> {
    crate::commands::projects::set_project_accept(&state.core, &conversation_id, &mode)
}

/// 项目里各成员每天的花费上限（成员 → 美元），没列的成员不限。
#[tauri::command]
pub fn set_project_spend_cap(state: State<'_, AppState>, conversation_id: String, caps: std::collections::BTreeMap<String, f64>) -> Result<ConversationDetail> {
    crate::commands::projects::set_project_spend_cap(&state.core, &conversation_id, caps)
}

/// 项目长期授权：用户写一段话（如「允许提交并推送 main，不 force push」），主脑和成员都当作用户原话授权。
#[tauri::command]
pub fn set_project_grants(
    state: State<'_, AppState>,
    conversation_id: String,
    grants: String,
) -> Result<ConversationDetail> {
    crate::commands::projects::set_project_grants(&state.core, &conversation_id, &grants)
}
