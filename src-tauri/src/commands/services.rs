//! 服务巡检/更新/回滚与独立封装成员运行时命令（S4b 主阵地）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY};
use crate::albion;
use crate::antigravity;
use crate::codex::RuntimeSnapshot;
use crate::core::Core;
use crate::opencode;
use crate::services::{self, CheckResult, PlanResult, ServiceInfo, UpdateStatus};
use crate::store::RunRecord;
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub const ENTRIES: &[CommandEntry] = &[
    CommandEntry {
        name: "service_inventory",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_service_inventory,
    },
    CommandEntry {
        name: "restart_service",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_restart_service,
    },
    CommandEntry {
        name: "check_service_update",
        access: Access::Read,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_check_service_update,
    },
    CommandEntry {
        name: "prepare_service_update",
        access: Access::DesktopOnly,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_prepare_service_update,
    },
    CommandEntry {
        name: "service_update_status",
        access: Access::Read,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_service_update_status,
    },
    CommandEntry {
        name: "refresh_models",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_refresh_models,
    },
    CommandEntry {
        name: "update_service",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_update_service,
    },
    CommandEntry {
        name: "apply_service_update",
        access: Access::DesktopOnly,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_apply_service_update,
    },
    CommandEntry {
        name: "rollback_service_update",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_rollback_service_update,
    },
    CommandEntry {
        name: "albion_status",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_albion_status,
    },
    CommandEntry {
        name: "connect_albion",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_connect_albion,
    },
    CommandEntry {
        name: "disconnect_albion",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_disconnect_albion,
    },
    CommandEntry {
        name: "send_albion_message",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_send_albion_message,
    },
    CommandEntry {
        name: "cancel_albion_run",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_cancel_albion_run,
    },
    CommandEntry {
        name: "opencode_status",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_opencode_status,
    },
    CommandEntry {
        name: "connect_opencode",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_connect_opencode,
    },
    CommandEntry {
        name: "disconnect_opencode",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_disconnect_opencode,
    },
    CommandEntry {
        name: "send_opencode_message",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_send_opencode_message,
    },
    CommandEntry {
        name: "cancel_opencode_run",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_cancel_opencode_run,
    },
    CommandEntry {
        name: "antigravity_status",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_antigravity_status,
    },
    CommandEntry {
        name: "connect_antigravity",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_connect_antigravity,
    },
    CommandEntry {
        name: "disconnect_antigravity",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_disconnect_antigravity,
    },
    CommandEntry {
        name: "send_antigravity_message",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_send_antigravity_message,
    },
    CommandEntry {
        name: "cancel_antigravity_run",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_cancel_antigravity_run,
    },
];

pub fn service_inventory(core: &Core) -> Vec<ServiceInfo> {
    services::inventory(core)
}

fn dispatch_service_inventory(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(service_inventory(core)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceIdArgs {
    service_id: String,
}

pub fn restart_service(core: &Core, service_id: &str) -> Result<RuntimeSnapshot, String> {
    services::restart_blocking(core, service_id, None)
}

fn dispatch_restart_service(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(restart_service(core, &a.service_id))
}

/// Re-detects one service while holding its maintenance lock, then asks the proper source
/// (npm registry, Hermes updater, or local runtime) for a current update check.
///
/// 严格 `acquire(check)` 租约覆盖 detect 与远程查询全程：`MaintenanceLock` 与整段
/// 工作都在阻塞线程上跑，网络 IO 不会卡住 async 命令，也不在任何 StoreMutex 作用域内
/// （`acquire` 早已释放 store 锁），因此不存在"持 store 锁做网络 IO"。
/// DSH / Codex 有应用内隔离安装槽和回滚；Hermes 使用自己的更新通道，Albion 只核对本地版本。
/// 各自的 `latest_version` / `update_available` 与 `check_source` 只在真实数据可得时填写，
/// 不把本地版本伪装成远程发行版。
pub fn check_service_update(core: &Core, service_id: &str) -> Result<CheckResult, String> {
    let _guard = services::acquire(core, service_id, "check")?;
    let info = services::detect(core, service_id)?;
    // DSH / Codex 从 npm 安装并使用隔离槽；Hermes 是从源码构建的桌面端，走自己的更新通道。
    // Hermes 的更新按钮交接给它自己的更新通道（见 service_updates::check_hermes 的说明）。
    let (latest_version, update_available, check_source, note, installed_override) =
        match service_id {
            "dsh-win" => {
                let data = crate::service_updates::data_directory(core)?;
                let (metadata, latest_is_newer) = crate::service_updates::check_release(
                    &data,
                    crate::service_updates::EXPECTED_PACKAGE,
                    info.installed_version.as_deref(),
                )?;
                (
                    Some(metadata.version),
                    latest_is_newer,
                    "npm-registry",
                    "已核对 npm 发行版本".to_string(),
                    None,
                )
            }
            "codex-win" => {
                let data = crate::service_updates::data_directory(core)?;
                let (metadata, latest_is_newer) = crate::service_updates::check_release(
                    &data,
                    crate::service_updates::CODEX_PACKAGE,
                    info.installed_version.as_deref(),
                )?;
                (
                    Some(metadata.version),
                    latest_is_newer,
                    "npm-registry",
                    "已核对 npm 发行版本".to_string(),
                    None,
                )
            }
            // Claude Code 自己会自动更新（有会话占着 exe 时会等它们退出）。同席每回合都新起
            // claude 进程，只有连接时读的版本和模型目录是旧的：磁盘版本不同就提示重启会话。
            "claude-win" => {
                let updated = services::claude_auto_updated(
                    info.runtime_version.as_deref(),
                    info.installed_version.as_deref(),
                );
                let note = match (updated, &info.installed_version) {
                    (Some(true), Some(installed)) => {
                        format!("Claude Code 已自动更新到 v{installed}，重启会话以应用")
                    }
                    _ => "Claude Code 会自己自动更新，同席不代更新".to_string(),
                };
                (None, updated, "local", note, None)
            }
            "hermes-win" => match crate::service_updates::hermes_repo() {
                Some(repo) => {
                    let (installed, available, note) = crate::service_updates::check_hermes(&repo)?;
                    (None, available, "hermes-update", note, installed)
                }
                None => (
                    None,
                    None,
                    "local",
                    "未找到 Hermes 的源码检出，仅核对本地版本".to_string(),
                    None,
                ),
            },
            _ => (
                None,
                None,
                "local",
                "仅核对本地版本，尚未查询远程发行".to_string(),
                None,
            ),
        };
    Ok(CheckResult {
        service_id: info.id,
        checked_at: services::now_ms(),
        runtime_version: info.runtime_version,
        installed_version: installed_override.or(info.installed_version),
        version_source: info.version_source,
        latest_version,
        update_available,
        check_source: check_source.to_string(),
        note,
    })
}

fn dispatch_check_service_update(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(check_service_update(core, &a.service_id))
}

/// 更新准备：DSH / Codex 走真实受管流程，Hermes / Albion 返回各自的通道限制。
///
/// 整段工作（含候选隔离安装、完整指纹与成员原生预检）都在同一个
/// `acquire(prepare)` 租约内，且整体跑在阻塞线程上：网络 / 磁盘 IO 不会卡住 async
/// 命令，也不在任何 StoreMutex 作用域内（`acquire` 返回前早已释放 store 锁）。
///
/// 候选准备成功才回报 `supported: true` 与持久计划 id / 候选版本；任何失败都保留受控 `Err`，
/// 绝不包装成"可切换"的 ready 计划。Hermes / Albion 保持 `supported: false` 且不下载候选。
pub fn prepare_service_update(core: &Core, service_id: &str) -> Result<PlanResult, String> {
    // 整个准备任务都由这一份 prepare 租约覆盖，成功后到这里才释放。
    let _guard = services::acquire(core, service_id, "prepare")?;
    if let Some(layout) = crate::service_install::layout_for(service_id) {
        // 真实准备：隔离安装候选 + 完整指纹 + 该成员的原生预检 + 持久计划。
        let data = crate::service_updates::data_directory(core)?;
        let plan = crate::service_updates::prepare_member(&data, &layout)?;
        return Ok(PlanResult {
            service_id: service_id.to_string(),
            supported: true,
            reason: "候选安装与原生预检通过，尚未切换".to_string(),
            plan_id: Some(plan.id),
            candidate_version: Some(plan.metadata.version),
            created_at: plan.created_at.to_string(),
        });
    }
    let reason = services::update_blocker(service_id)?;
    Ok(PlanResult {
        service_id: service_id.to_string(),
        supported: false,
        reason: reason.to_string(),
        plan_id: None,
        candidate_version: None,
        created_at: services::now_ms(),
    })
}

fn dispatch_prepare_service_update(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(prepare_service_update(core, &a.service_id))
}

/// 从槽自己的 `package.json` manifest 读版本；路径或 JSON 坏掉一律 `None`：
/// 读不出来就不算版本成功，绝不回退到别处去猜一个版本出来。
fn slot_manifest_version(root: &Path, package: &str) -> Option<String> {
    let version = crate::service_updates::manifest_at(root, package).ok()?.0;
    (!version.trim().is_empty()).then_some(version)
}

/// 受管更新的只读状态：生效版本、可回滚版本，以及与当前 state 对齐的 ready 计划。
///
/// 只读本机安装槽与计划目录：不 fetch 远程版本、不下载、不跑 prepare 的整树 fingerprint
/// 预演（UI 轮询因此不会被卡住），不碰任何私聊内容，只回报版本 / id，不回传计划 JSON 原文。
/// 受管 state 自身损坏（`read_state` Err）与计划目录读取失败都原样返回 Err，不用空状态
/// 掩盖问题；非 DSH（以及没有受管槽的 DSH）如实回报 `managed: false`。
pub fn service_update_status(core: &Core, service_id: &str) -> Result<UpdateStatus, String> {
    services::ensure_managed(service_id)?;
    // 没有受管安装槽的成员：不替它们编造受管状态。
    let Some(layout) = crate::service_install::layout_for(service_id) else {
        return Ok(UpdateStatus {
            service_id: service_id.to_string(),
            managed: false,
            active_version: None,
            previous_version: None,
            ready_plan_id: None,
            candidate_version: None,
            rollback_available: false,
        });
    };
    let data = crate::service_updates::data_directory(core)?;
    managed_update_status(&data, &layout, service_id)
}

fn dispatch_service_update_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(service_update_status(core, &a.service_id))
}

/// 受管成员自己的安装 / 候选 / 回滚状态（按布局，DSH 与 Codex 共用）。
fn managed_update_status(
    data: &Path,
    layout: &crate::service_install::Layout,
    service_id: &str,
) -> Result<UpdateStatus, String> {
    let state = crate::service_install::read_state_for(data, layout)?;
    let managed = state.active.is_some();
    // 生效版本只认当前槽自己的 manifest；没有受管槽就没有版本可报。
    let active_version = if managed {
        let root = crate::service_install::package_path_for(data, layout)?;
        slot_manifest_version(&root, layout.package)
    } else {
        None
    };
    // ready 计划：base_state 的 revision / active / previous 必须与当前 state 全等，
    // 且不能是已经生效的那个 plan；命中多个时取最近创建的一个。
    let candidate = crate::service_plans::list_plans(data, layout)?
        .into_iter()
        .filter(|plan| {
            state.active.as_deref() != Some(plan.id.as_str())
                && plan.base_state.revision == state.revision
                && plan.base_state.active == state.active
                && plan.base_state.previous == state.previous
        })
        .max_by_key(|plan| plan.created_at);
    let (ready_plan_id, candidate_version) = match candidate {
        Some(plan) => (Some(plan.id), Some(plan.metadata.version)),
        None => (None, None),
    };
    // receipt 长期有效：active 槽的 receipt 读得出来、且回滚目标确实读得出来（外部安装
    // 还要 manifest 指纹与 receipt 记录一致），才算能回滚，不做过期判断。
    let mut previous_version = None;
    let mut rollback_available = false;
    if let Some(active_id) = state.active.as_deref() {
        if let Ok(receipt) = crate::service_plans::load_receipt(data, layout, active_id) {
            let previous = match receipt.base_state.active.as_deref() {
                // 槽根下的 node_modules 包目录才是 manifest 目录，槽根不是包。
                Some(old_id) => {
                    let root = crate::service_install::slot_package_for(data, layout, old_id)?;
                    slot_manifest_version(&root, layout.package)
                }
                // 第一次受管激活：被换掉的是外部安装。
                // 只有它的 manifest 指纹仍与 receipt 记录一致，退回的才是原来那一份。
                None => crate::service_install::external(layout)
                    .ok()
                    .and_then(|external| {
                        crate::service_updates::manifest_at(&external, layout.package)
                            .ok()
                            .filter(|(_, sha256)| *sha256 == receipt.base_manifest_sha256)
                            .and_then(|(version, _)| {
                                (!version.trim().is_empty()).then_some(version)
                            })
                    }),
            };
            // 读不出来就只有 None / false：绝不把读失败的槽标成可回滚。
            if let Some(version) = previous {
                previous_version = Some(version);
                rollback_available = true;
            }
        }
    }
    Ok(UpdateStatus {
        service_id: service_id.to_string(),
        managed,
        active_version,
        previous_version,
        ready_plan_id,
        candidate_version,
        rollback_available,
    })
}

/// 「刷新模型」：不重启、不占维护租约，只让运行时把模型目录重读一遍；正在跑的对话不受影响。
pub fn refresh_models(core: &Core, service_id: &str) -> Result<RuntimeSnapshot, String> {
    match service_id {
        "codex-win" => core.codex.refresh_models(),
        "hermes-win" => core.hermes.refresh_models(),
        "dsh-win" => core.dsh.refresh_models(),
        "claude-win" => core.claude.refresh_models(),
        "opencode-win" => core.opencode.refresh_models(),
        "antigravity-win" => core.antigravity.refresh_models(),
        "albion-wsl" => core.albion.refresh_models(),
        _ => Err("未知的成员".to_string()),
    }
}

fn dispatch_refresh_models(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(refresh_models(core, &a.service_id))
}

/// 一键更新：更新到最新版并接回同席。
///
/// DSH / Codex 有新版就走受管的隔离安装 + 切换（可回退）；Claude / OpenCode / Antigravity /
/// Hermes 停掉运行时后跑它们自己的更新命令；最后都重新连接，用上新版本。Albion 如实拒绝。
pub fn update_service(core: &Core, service_id: &str) -> Result<RuntimeSnapshot, String> {
    let Some(layout) = crate::service_install::layout_for(service_id) else {
        let command = match service_id {
            "claude-win" => "claude update".to_string(),
            "opencode-win" => "opencode upgrade".to_string(),
            "antigravity-win" => "agy update".to_string(),
            // 与 check_hermes 同一个入口；没找到源码检出就退回 PATH 上的 hermes。
            "hermes-win" => crate::service_updates::hermes_repo()
                .map(|repo| repo.join(".venv").join("Scripts").join("hermes.exe"))
                .filter(|exe| exe.is_file())
                .map(|exe| format!("& '{}' update", exe.display().to_string().replace('\'', "''")))
                .unwrap_or_else(|| "hermes update".to_string()),
            _ => return Err(services::update_blocker(service_id)?.to_string()),
        };
        return services::restart_blocking(core, service_id, Some(&command));
    };
    let plan = {
        let _guard = services::acquire(core, service_id, "prepare")?;
        let data = crate::service_updates::data_directory(core)?;
        let info = services::detect(core, service_id)?;
        let (_, newer) = crate::service_updates::check_release(
            &data,
            layout.package,
            info.installed_version.as_deref(),
        )?;
        match newer {
            Some(true) => Some(crate::service_updates::prepare_member(&data, &layout)?),
            _ => None,
        }
    };
    if let Some(plan) = plan {
        crate::service_apply::apply_member(core, &layout, &plan.id)?;
    }
    services::restart_blocking(core, service_id, None)
}

fn dispatch_update_service(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(update_service(core, &a.service_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyServiceUpdateArgs {
    service_id: String,
    plan_id: String,
}

/// 受管更新的切换命令：只有拥有受管 Layout 的成员可启用候选。
///
/// 未知成员与无受管 Layout 的成员如实拒绝。DSH / Codex 的切换整体交给
/// `crate::service_apply::apply_member`，它自己持严格租约覆盖全程，所以这里**不**再 `acquire`，
/// 否则同一租约自我冲突会死锁。
pub fn apply_service_update(
    core: &Core,
    service_id: &str,
    plan_id: &str,
) -> Result<RuntimeSnapshot, String> {
    let Some(layout) = crate::service_install::layout_for(service_id) else {
        return Err(services::update_blocker(service_id)?.to_string());
    };
    crate::service_apply::apply_member(core, &layout, plan_id)
}

fn dispatch_apply_service_update(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ApplyServiceUpdateArgs = parse_args(args)?;
    to_json(apply_service_update(core, &a.service_id, &a.plan_id))
}

/// 受管更新的回滚命令：只有拥有受管 Layout 的成员可回滚。
///
/// 无受管 Layout 的成员如实拒绝。DSH / Codex 的真实回滚整体交给 `rollback_member`：它自己持严格
/// 租约覆盖全程，所以这里**不**再 `acquire`，否则同一租约自我冲突会死锁。
pub fn rollback_service_update(core: &Core, service_id: &str) -> Result<RuntimeSnapshot, String> {
    let Some(layout) = crate::service_install::layout_for(service_id) else {
        return Err(services::update_blocker(service_id)?.to_string());
    };
    crate::service_apply::rollback_member(core, &layout)
}

fn dispatch_rollback_service_update(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(rollback_service_update(core, &a.service_id))
}

pub fn albion_status_of(brain: &albion::Brain) -> RuntimeSnapshot {
    brain.snapshot()
}

fn dispatch_albion_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(albion_status_of(&core.albion)))
}

pub fn connect_albion_of(core: &Core, brain: &albion::Brain) -> Result<RuntimeSnapshot, String> {
    // 连接维护互斥：guard 覆盖整个连接过程，与维护/重启串行。
    let _guard = services::acquire(core, "albion-wsl", "connect")?;
    brain.connect()
}

fn dispatch_connect_albion(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_albion_of(core, &core.albion))
}

pub fn disconnect_albion_of(core: &Core, brain: &albion::Brain) -> Result<RuntimeSnapshot, String> {
    // store 原子 shutdown 标记挡群聊/项目、放行 privateRun；guard 到函数结束才清。
    let _guard = services::acquire_shutdown(core, "albion-wsl")?;
    brain.stop();
    Ok(brain.snapshot())
}

fn dispatch_disconnect_albion(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_albion_of(core, &core.albion))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendMessageArgs {
    conversation_id: String,
    message_id: String,
    content: String,
}

pub fn send_albion_message_of(
    brain: &Arc<albion::Brain>,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    brain.send(conversation_id, message_id, content)
}

fn dispatch_send_albion_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendMessageArgs = parse_args(args)?;
    to_json(send_albion_message_of(
        &core.albion,
        &a.conversation_id,
        &a.message_id,
        &a.content,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdArgs {
    conversation_id: String,
}

pub fn cancel_albion_run_of(
    brain: &albion::Brain,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    brain.cancel(conversation_id)
}

fn dispatch_cancel_albion_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_albion_run_of(&core.albion, &a.conversation_id))
}

pub fn opencode_status_of(runtime: &Arc<crate::hermes::Runtime>) -> RuntimeSnapshot {
    runtime.snapshot()
}

fn dispatch_opencode_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(opencode_status_of(&core.opencode)))
}

pub fn connect_opencode_of(
    core: &Core,
    runtime: &Arc<crate::hermes::Runtime>,
) -> Result<RuntimeSnapshot, String> {
    let _guard = services::acquire(core, opencode::AGENT_ID, "connect")?;
    runtime.connect()
}

fn dispatch_connect_opencode(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_opencode_of(core, &core.opencode))
}

pub fn disconnect_opencode_of(
    core: &Core,
    runtime: &Arc<crate::hermes::Runtime>,
) -> Result<RuntimeSnapshot, String> {
    let _guard = services::acquire_shutdown(core, opencode::AGENT_ID)?;
    runtime.stop();
    Ok(runtime.snapshot())
}

fn dispatch_disconnect_opencode(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_opencode_of(core, &core.opencode))
}

pub fn send_opencode_message_of(
    runtime: &Arc<crate::hermes::Runtime>,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    runtime.send(conversation_id, message_id, content)
}

fn dispatch_send_opencode_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendMessageArgs = parse_args(args)?;
    to_json(send_opencode_message_of(
        &core.opencode,
        &a.conversation_id,
        &a.message_id,
        &a.content,
    ))
}

pub fn cancel_opencode_run_of(
    runtime: &Arc<crate::hermes::Runtime>,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    runtime.cancel(conversation_id)
}

fn dispatch_cancel_opencode_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_opencode_run_of(&core.opencode, &a.conversation_id))
}

pub fn antigravity_status_of(runtime: &Arc<crate::hermes::Runtime>) -> RuntimeSnapshot {
    runtime.snapshot()
}

fn dispatch_antigravity_status(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(antigravity_status_of(&core.antigravity)))
}

pub fn connect_antigravity_of(
    core: &Core,
    runtime: &Arc<crate::hermes::Runtime>,
) -> Result<RuntimeSnapshot, String> {
    let _guard = services::acquire(core, antigravity::AGENT_ID, "connect")?;
    runtime.connect()
}

fn dispatch_connect_antigravity(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(connect_antigravity_of(core, &core.antigravity))
}

pub fn disconnect_antigravity_of(
    core: &Core,
    runtime: &Arc<crate::hermes::Runtime>,
) -> Result<RuntimeSnapshot, String> {
    let _guard = services::acquire_shutdown(core, antigravity::AGENT_ID)?;
    runtime.stop();
    Ok(runtime.snapshot())
}

fn dispatch_disconnect_antigravity(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(disconnect_antigravity_of(core, &core.antigravity))
}

pub fn send_antigravity_message_of(
    runtime: &Arc<crate::hermes::Runtime>,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<RunRecord, String> {
    runtime.send(conversation_id, message_id, content)
}

fn dispatch_send_antigravity_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SendMessageArgs = parse_args(args)?;
    to_json(send_antigravity_message_of(
        &core.antigravity,
        &a.conversation_id,
        &a.message_id,
        &a.content,
    ))
}

pub fn cancel_antigravity_run_of(
    runtime: &Arc<crate::hermes::Runtime>,
    conversation_id: &str,
) -> Result<RuntimeSnapshot, String> {
    runtime.cancel(conversation_id)
}

fn dispatch_cancel_antigravity_run(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(cancel_antigravity_run_of(&core.antigravity, &a.conversation_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn entries_are_complete_unique_and_classified() {
        assert_eq!(ENTRIES.len(), 24);

        let mut seen = HashSet::new();
        for entry in ENTRIES {
            assert!(seen.insert(entry.name), "duplicate command {}", entry.name);
        }

        let count = |access: Access| ENTRIES.iter().filter(|entry| entry.access == access).count();
        assert_eq!(count(Access::Read), 6);
        assert_eq!(count(Access::Write), 16);
        assert_eq!(count(Access::DesktopOnly), 2);

        // 桌面专属：准备与切换候选，远程网关一律拒绝。
        for name in ["prepare_service_update", "apply_service_update"] {
            let entry = ENTRIES.iter().find(|entry| entry.name == name).unwrap();
            assert_eq!(entry.access, Access::DesktopOnly, "{name}");
        }
        // 起进程 / 读磁盘的命令标 Blocking，纯内存快照标 Fast。
        for name in [
            "connect_albion",
            "connect_opencode",
            "connect_antigravity",
            "restart_service",
        ] {
            let entry = ENTRIES.iter().find(|entry| entry.name == name).unwrap();
            assert_eq!(entry.exec, ExecMode::Blocking, "{name}");
        }
        for name in [
            "albion_status",
            "opencode_status",
            "antigravity_status",
            "send_albion_message",
        ] {
            let entry = ENTRIES.iter().find(|entry| entry.name == name).unwrap();
            assert_eq!(entry.exec, ExecMode::Fast, "{name}");
        }
    }

    #[test]
    fn args_accept_camel_case_from_frontend_and_gateway() {
        let ids: ServiceIdArgs = parse_args(json!({"serviceId": "codex-win"})).unwrap();
        assert_eq!(ids.service_id, "codex-win");

        let apply: ApplyServiceUpdateArgs =
            parse_args(json!({"serviceId": "dsh-win", "planId": "p1"})).unwrap();
        assert_eq!(
            (apply.service_id.as_str(), apply.plan_id.as_str()),
            ("dsh-win", "p1")
        );

        let send: SendMessageArgs =
            parse_args(json!({"conversationId": "c1", "messageId": "m1", "content": "hi"}))
                .unwrap();
        assert_eq!(send.conversation_id, "c1");
        assert_eq!(send.message_id, "m1");
        assert_eq!(send.content, "hi");

        let cancel: ConversationIdArgs = parse_args(json!({"conversationId": "c1"})).unwrap();
        assert_eq!(cancel.conversation_id, "c1");

        // snake_case（旧式）不再被接受：前端与网关切的是 camelCase。
        assert!(parse_args::<SendMessageArgs>(
            json!({"conversation_id": "c1", "message_id": "m1", "content": "hi"})
        )
        .is_err());
    }
}
