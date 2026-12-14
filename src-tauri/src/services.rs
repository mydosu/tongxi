//! Read-only service inventory for the five runtimes, maintenance lock,
//! per-member update checks, and DSH / Codex managed update transactions.

use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::Manager;

/// Managed services, in the order the inventory reports them.
const MANAGED: [(&str, &str); 7] = [
    ("codex-win", "Codex"),
    ("hermes-win", "Hermes"),
    ("dsh-win", "DSH"),
    ("claude-win", "Claude"),
    ("opencode-win", "OpenCode"),
    ("antigravity-win", "Antigravity"),
    ("albion-wsl", "Albion"),
];

#[derive(Serialize)]
pub struct ServiceInfo {
    pub id: String,
    pub name: String,
    pub connection: String,
    pub executable: Option<String>,
    pub runtime_version: Option<String>,
    pub installed_version: Option<String>,
    /// `handshake` / `unknown` for the running version, or the install metadata
    /// origin (`executable` / `manifest`) when `installed_version` is filled in.
    pub version_source: String,
    pub busy: bool,
    pub update_state: String,
    /// 版本在不在同席验证过的表里（diagnostics::VERIFIED）；None 是没测到版本。
    pub verified: Option<bool>,
}

/// Result of an update check. The installed side is always read locally; DSH and
/// Codex additionally ask the npm registry, and `check_source`/`latest_version`
/// say so explicitly instead of dressing a local version up as "latest".
#[derive(Serialize)]
pub struct CheckResult {
    pub service_id: String,
    pub checked_at: String,
    pub runtime_version: Option<String>,
    pub installed_version: Option<String>,
    pub version_source: String,
    /// Remote release version, only filled in when a real remote query ran.
    pub latest_version: Option<String>,
    /// `Some` only when the remote release was actually compared with the
    /// installed version; `None` means "not checked remotely", never "no update".
    pub update_available: Option<bool>,
    /// `npm-registry`, `hermes-update`, or `local`, according to the actual source.
    pub check_source: String,
    pub note: String,
}

/// Update-plan evaluation. `supported: false` means "no executable plan", and the
/// two plan fields stay `None` — never a placeholder id or a guessed version.
///
/// DSH 与 Codex 经专用隔离安装槽、完整指纹、原生预检和持久计划准备候选；
/// 另外两个服务只回报各自更新通道的限制，不假装存在应用内候选。
#[derive(Serialize)]
pub struct PlanResult {
    pub service_id: String,
    pub supported: bool,
    pub reason: String,
    /// 持久计划的 id；只有真的写出了计划才会有值。
    pub plan_id: Option<String>,
    /// 预演选中的候选版本；没有候选一律 `None`，绝不拿本地版本充数。
    pub candidate_version: Option<String>,
    pub created_at: String,
}

/// 受管更新的只读状态快照。`managed: false` 表示这个服务没有受管安装槽，此时其余
/// 字段一律 `None` / `false`，绝不把它伪装成"也有受管更新"。
#[derive(Serialize)]
pub struct UpdateStatus {
    pub service_id: String,
    /// 只有确实存在受管槽（`state.active`）才为 `true`。
    pub managed: bool,
    /// 当前生效槽 manifest 里的版本；路径或 JSON 坏掉时保持 `None`。
    pub active_version: Option<String>,
    /// 回滚会退回的版本：有基线槽就读它的 manifest，否则读外部安装的 manifest。
    pub previous_version: Option<String>,
    /// 与当前 state 完全对齐的最近一个持久计划的 id；没有就是 `None`。
    pub ready_plan_id: Option<String>,
    /// 同一个计划的候选版本；绝不拿本地版本充数。
    pub candidate_version: Option<String>,
    /// 只有 active 槽存在、receipt 可读，且回滚目标 manifest 确实读得出来（外部安装
    /// 还要求它的 manifest 指纹与 receipt 记录一致）时才为 `true`。
    pub rollback_available: bool,
}

/// One held maintenance lock.
#[derive(Debug)]
pub struct LockState {
    pub operation: String,
    #[allow(dead_code)] // Recorded for the next batch's maintenance diagnostics.
    pub acquired_at: u64,
}

/// Serializes maintenance per service. Clones share the same underlying lock map.
#[derive(Clone, Default, Debug)]
pub struct MaintenanceLock {
    inner: Arc<Mutex<HashMap<String, LockState>>>,
}

/// RAII handle: dropping it always releases the service lock, so every early
/// `?` return (and any panic the framework catches) still frees the lock.
///
/// 除了本进程的维护 map，它还持有 store 里的原子维护标记。`Drop` 先在一个很短的
/// StoreMutex 作用域内清掉自己的标记，然后才释放维护 map：两把锁不会同时持有。
pub struct LockGuard<'a> {
    lock: &'a MaintenanceLock,
    service_id: String,
    /// 只有 `acquire` 成功写下 store 标记后才是 `Some`；裸 `register`（测试，以及
    /// 下一批的重启路径在接 store 之前）保持 `None`，`Drop` 据此决定是否需要清理标记。
    store: Option<Arc<Mutex<crate::store::Store>>>,
}

/// `crate::store::Store` 没有实现 `Debug`，而测试需要对 `register` 用
/// `unwrap_err`（要求 Ok 侧实现 `Debug`）。这里手写 `Debug`，只打印 service_id，
/// 不打印 store 内容，也不暴露任何凭据。
impl std::fmt::Debug for LockGuard<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LockGuard")
            .field("service_id", &self.service_id)
            .finish()
    }
}

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        if let Some(store) = self.store.take() {
            // 短作用域：拿到 StoreMutex 只为清掉本次自己的标记，随即释放。
            let mut store = match store.lock() {
                Ok(store) => store,
                // poison 恢复：标记只是普通数据，清理它是安全的。
                Err(poisoned) => poisoned.into_inner(),
            };
            // 清理属于尽力而为：Drop 不 panic，也不把错误抛给调用方。
            let _ = store.end_service_maintenance(&self.service_id);
        }
        // StoreMutex 已释放，此时才去释放维护 map，不会同时持两把锁。
        self.lock.release(&self.service_id);
    }
}

impl MaintenanceLock {
    /// Registers a lock unless one exists or the runtime is busy.
    /// `busy` is passed in so the state machine stays testable without an app.
    pub fn register<'a>(
        &'a self,
        service_id: &str,
        operation: &str,
        busy: bool,
    ) -> Result<LockGuard<'a>, String> {
        let mut locks = self
            .inner
            .lock()
            .map_err(|_| "维护锁暂不可用，请重启软件".to_string())?;
        if let Some(existing) = locks.get(service_id) {
            return Err(format!("该服务正在维护：{}", existing.operation));
        }
        if busy {
            return Err("运行中，先等待或停止".to_string());
        }
        locks.insert(
            service_id.to_string(),
            LockState {
                operation: operation.to_string(),
                acquired_at: now_millis(),
            },
        );
        Ok(LockGuard {
            lock: self,
            service_id: service_id.to_string(),
            store: None,
        })
    }

    /// Releases one service. A future batch that restarts child processes must
    /// refresh that runtime's snapshot/state here before returning.
    pub fn release(&self, service_id: &str) {
        if let Ok(mut locks) = self.inner.lock() {
            locks.remove(service_id);
        }
    }

    /// 该服务此刻是否被本进程的维护租约占住。map 中毒时保守返回 `true`：宁可当作
    /// 维护中，也不谎报空闲。只读判断，不占锁、不改状态。
    pub fn held(&self, service_id: &str) -> bool {
        match self.inner.lock() {
            Ok(locks) => locks.contains_key(service_id),
            Err(_) => true,
        }
    }
}

fn now_millis() -> u64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_millis() as u64,
        Err(_) => 0,
    }
}

pub(crate) fn now_ms() -> String {
    now_millis().to_string()
}

pub(crate) fn ensure_managed(service_id: &str) -> Result<&'static str, String> {
    MANAGED
        .iter()
        .find(|(id, _)| *id == service_id)
        .map(|(_, name)| *name)
        .ok_or_else(|| format!("未知服务：{service_id}"))
}

/// Codex exposes its installed version only through a fast `--version` probe.
fn codex_installed() -> (Option<String>, &'static str) {
    let Some(executable) = crate::codex::discover_executable() else {
        return (None, "unknown");
    };
    match crate::codex::native_version(&executable) {
        Some(version) if !version.trim().is_empty() => (Some(version), "executable"),
        _ => (None, "unknown"),
    }
}

/// Claude Code reports its installed version through `claude --version`.
fn claude_installed() -> (Option<String>, &'static str) {
    match crate::claude::discover_executable()
        .as_deref()
        .and_then(crate::claude::native_version)
    {
        Some(version) => (Some(version), "executable"),
        None => (None, "unknown"),
    }
}

/// DSH installs ship a package.json inside this app's own install slot; read its
/// version without connecting. A missing/broken manifest stays `unknown` instead
/// of falling back to some external installation path.
fn dsh_installed(data: &Path) -> (Option<String>, &'static str) {
    let Ok(root) = crate::service_install::dsh_path(data) else {
        return (None, "invalid-managed-state");
    };
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else {
        return (None, "unknown");
    };
    let version = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| value["version"].as_str().map(str::to_owned))
        .filter(|version| !version.trim().is_empty());
    match version {
        Some(version) => (Some(version), "manifest"),
        None => (None, "unknown"),
    }
}

/// A runtime is busy while connecting or while a run is starting/running/cancelling.
fn snapshot_busy(snapshot: &crate::codex::RuntimeSnapshot) -> bool {
    snapshot.connection == "connecting"
        || snapshot.active.as_ref().is_some_and(|active| {
            matches!(
                active.record.status.as_str(),
                "starting" | "running" | "cancelling"
            )
        })
}

/// Normalizes a runtime snapshot; `version` is only the handshake version.
/// `installed` carries the installation version and where it came from, so a
/// missing detection stays honestly `None` / `unknown`.
pub fn from_snapshot(
    id: &str,
    name: &str,
    snapshot: &crate::codex::RuntimeSnapshot,
    installed: (Option<String>, &'static str),
) -> ServiceInfo {
    let busy = snapshot_busy(snapshot);

    let (installed_version, installed_source) = installed;
    let version_source = if installed_version.is_some() {
        installed_source.to_string()
    } else if snapshot.version.is_some() {
        "handshake".to_string()
    } else {
        "unknown".to_string()
    };
    let verified = crate::diagnostics::verified(id, snapshot.version.as_deref().or(installed_version.as_deref()));

    ServiceInfo {
        id: id.to_string(),
        name: name.to_string(),
        connection: snapshot.connection.clone(),
        executable: snapshot.executable.clone(),
        runtime_version: snapshot.version.clone(),
        installed_version,
        version_source,
        busy,
        // Update checking is not implemented yet, so never claim a fake "latest".
        update_state: "unchecked".to_string(),
        verified,
    }
}

/// Re-runs the existing detection for one service: no download, no install
/// change, only a fresh snapshot plus the installed-version probe.
///
/// 追加两层真实状态：本进程维护 map 里的租约（连接 / 检查 / 准备 / 切换 / 重启 /
/// 回滚）一律算忙并报 `maintenance`；DSH 非维护时按受管 state 报 `managed` 或
/// `external`，state 读不出来就 Err，绝不把未知状态标成 managed 成功。
pub fn detect(core: &crate::core::Core, service_id: &str) -> Result<ServiceInfo, String> {
    let name = ensure_managed(service_id)?;
    let snapshot = core
        .runtime_snapshot(service_id)
        .ok_or_else(|| format!("未知服务：{service_id}"))?;
    let installed = match service_id {
        "codex-win" => codex_installed(),
        "claude-win" => claude_installed(),
        "dsh-win" => {
            // 已激活槽也走这里：安装版本从本 app 的安装槽 manifest 读，读不到就受控地
            // 报 unknown，绝不回退到外部安装目录去猜。
            match crate::service_updates::data_directory(core) {
                Ok(data) => dsh_installed(&data),
                Err(_) => (None, "unknown"),
            }
        }
        _ => (None, "unknown"),
    };
    let mut info = from_snapshot(service_id, name, &snapshot, installed);
    // 本进程维护 map 里的租约同样算忙：维护期间如实报 `maintenance`，不伪装成普通运行中。
    let maintenance = core.maintenance.held(service_id);
    info.busy = info.busy || maintenance;
    if maintenance {
        info.update_state = "maintenance".to_string();
    } else if service_id == "dsh-win" {
        // 受管 state 未知 / 损坏时原样 Err：绝不把它标成受管安装的成功状态。
        let data = crate::service_updates::data_directory(core)?;
        info.update_state = match crate::service_install::read_state(&data)?.active {
            Some(_) => "managed".to_string(),
            None => "external".to_string(),
        };
    }
    Ok(info)
}

fn runtime_busy(core: &crate::core::Core, service_id: &str) -> bool {
    core.runtime_snapshot(service_id)
        .as_ref()
        .is_some_and(snapshot_busy)
}

/// Takes the maintenance lock for one service.
///
/// 顺序固定：(1) `ensure_managed`；(2) `register` 占住本进程的维护 map；
/// (3) 在短 StoreMutex 作用域内 `begin_service_maintenance`，由 store 原子标记该
/// 成员已被维护占用 —— 这一个原子标记同时覆盖运行、项目任务与群讨论发言三类入口；
/// (4) StoreMutex 释放之后，再查 runtime 快照的 connecting / 活动 run。
///
/// 第 (3) 步失败（StoreMutex 中毒同样算失败）就直接返回 Err：此时 `guard` 里还没有
/// store，`Drop` 不会去清理标记，因此不可能误清别人写下的标记，只释放维护 map。
/// 第 (4) 步命中 busy 也返回 Err，`Drop` 会先清掉本次自己的标记再释放维护 map。
///
/// ponytail: 运行 / 项目 / 群讨论的受理入口已接齐 `acquire`，并与 store 的原子标记、
/// 这里的运行检查一起挡住并发；主动断开走 `acquire_shutdown`（放行
/// privateRun，好让本 app 停掉自己的私聊会话），整服务重启走 `acquire(..., "restart")`。
/// 命令层的 handle / UI 接线留到下一批。
pub fn acquire<'a>(
    core: &'a crate::core::Core,
    service_id: &str,
    operation: &str,
) -> Result<LockGuard<'a>, String> {
    ensure_managed(service_id)?;
    let mut guard = core.maintenance.register(service_id, operation, false)?;
    let store = core.store.clone();
    {
        // store 中毒说明维护标记可能只写了一半：宁可拒绝进入维护，也不继续用它。
        let mut store_guard = store
            .lock()
            .map_err(|_| "项目状态暂不可用，请重启软件".to_string())?;
        if operation == "connect" {
            store_guard.begin_service_connect(service_id)?;
        } else {
            store_guard.begin_service_maintenance(service_id)?;
        }
    }
    // 标记成功写入后 guard 才接管 store，`Drop` 才会负责清理它。
    guard.store = Some(store);
    // 主脑派的活也是成员会话里的运行，这里一并挡住。
    if runtime_busy(core, service_id) {
        return Err("运行中，先等待或停止".to_string());
    }
    Ok(guard)
}

/// Takes the maintenance lock for this app's own service shutdown / disconnect.
///
/// 顺序与 `acquire` 一致：(1) `ensure_managed`；(2) `register` 占住本进程维护 map；
/// (3) 在短 StoreMutex 作用域内 `begin_service_shutdown`，由 store 原子标记该成员；
/// (4) StoreMutex 释放后，只兜底查主脑派给该成员、还没交回的活。
///
/// `begin_service_shutdown` 与 maintenance 一样严格挡 project / group 忙态，但**放行**
/// privateRun：主动断开本来就是要停掉本 app 自己的私聊会话，所以这里不再查 runtime
/// 快照的 connecting / 活动 run（那是 `acquire` 的严格门禁），也不用 `runtime_busy`
/// 拒绝私聊忙态。
///
/// 第 (3) 步失败（含 StoreMutex 中毒）直接返回 Err：此时 `guard.store` 仍是 `None`，
/// `Drop` 不会去清任何标记，只释放维护 map，因此不可能误清别人写下的 flag。
/// 第 (4) 步命中 busy 也返回 Err，`Drop` 会先清掉本次自己的标记再释放维护 map。
/// 三个 `disconnect_*` 与 `albion::disconnect_albion` 已接到这里。
pub fn acquire_shutdown<'a>(
    core: &'a crate::core::Core,
    service_id: &str,
) -> Result<LockGuard<'a>, String> {
    ensure_managed(service_id)?;
    // 维护 map 已有同 service 的 connect / restart 时，这里就会拒绝。
    let mut guard = core.maintenance.register(service_id, "disconnect", false)?;
    let store = core.store.clone();
    {
        // store 中毒说明标记可能只写了一半：宁可拒绝断开，也不带着半截状态继续。
        let mut store_guard = store
            .lock()
            .map_err(|_| "项目状态暂不可用，请重启软件".to_string())?;
        store_guard.begin_service_shutdown(service_id)?;
    }
    // 标记成功写入后 guard 才接管 store，`Drop` 才会负责清理它。
    guard.store = Some(store);
    // 断开不能踩主脑派给它、还没交回的活。
    let busy = guard.store.as_ref().map_or(true, |store| store.lock().map_or(true, |store| store.brain_busy(service_id)));
    if busy {
        return Err("该成员手上有主脑派的活，请等它交回或先停止".to_string());
    }
    Ok(guard)
}

/// Why a member without a managed install layout cannot be updated in place yet. One honest sentence each.
///
/// 有受管布局的成员（`layout_for` 命中）不走这里：它们走 prepare / apply / rollback。
pub(crate) fn update_blocker(service_id: &str) -> Result<&'static str, String> {
    ensure_managed(service_id)?;
    Ok(match service_id {
        "hermes-win" => {
            "Hermes 由它自己的更新器管理：同席只做只读的远程核对，更新交接给它自己的通道。"
        }
        "claude-win" => {
            "Claude Code 会自己自动更新：同席只比较运行版本和已安装版本，更新了就提示重启会话。"
        }
        "opencode-win" => "OpenCode 用它自己的 `opencode upgrade` 更新：同席不代更新，更新后重启会话即可。",
        "antigravity-win" => "Antigravity 用它自己的 `agy update` 更新：同席不代更新，更新后重启会话即可。",
        "albion-wsl" => {
            "Albion 位于 WSL 内并带有本地定制改动，直接覆盖会丢失定制，暂不支持自动更新。"
        }
        _ => return Err(format!("该服务暂不支持受管更新：{service_id}")),
    })
}

/// 磁盘上的 Claude 和连接时的不是同一版：自己更新过了。任一版本没测到就不下结论。
pub(crate) fn claude_auto_updated(running: Option<&str>, installed: Option<&str>) -> Option<bool> {
    Some(running? != installed?)
}

/// 更新检查的薄壳：维护租约与远程核对都在阻塞线程上的
/// `crate::commands::services::check_service_update` 里完成。
#[tauri::command]
pub async fn check_service_update(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<CheckResult, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::check_service_update(&core, &service_id)
    })
    .await
    .map_err(|_| "检查任务未正常完成，请重试".to_string())?
}

/// 更新准备的薄壳：整段 prepare 租约都在阻塞线程上的
/// `crate::commands::services::prepare_service_update` 里完成。
#[tauri::command]
pub async fn prepare_service_update(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<PlanResult, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::prepare_service_update(&core, &service_id)
    })
    .await
    .map_err(|_| "准备任务未正常完成，请重试".to_string())?
}

/// 受管更新状态的薄壳：只读安装槽与计划目录，逻辑在 `commands::services`。
#[tauri::command]
pub fn service_update_status(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<UpdateStatus, String> {
    let core = app.state::<Arc<crate::core::Core>>();
    crate::commands::services::service_update_status(&core, &service_id)
}

/// 阻塞线程里做的整服务重启：停掉本 app 自己持有的运行时，再重新连接。
///
/// 只碰本进程 own 的 runtime（Codex / Hermes / DSH / Albion）不杀外部 gateway，
/// 也不动系统服务。严格租约在 stop + connect 全程持有，`_guard` 到函数结束（快照
/// 已经在手）才释放。连接失败就把运行时给出的真实错误原样返回，不假报成功。
/// 已由已注册的 `restart_service` 命令在阻塞线程上调用。
pub(crate) fn restart_blocking(
    core: &crate::core::Core,
    service_id: &str,
    update: Option<&str>,
) -> Result<crate::codex::RuntimeSnapshot, String> {
    // `acquire` 会写 store 标记并挡 project / group / private；未知 id 也在这里被拒。
    let _guard = acquire(core, service_id, "restart")?;
    // 停掉后（exe 不再被占用）跑成员自己的更新命令；更新失败也先重新接上，再报错。
    macro_rules! cycle {
        ($runtime:expr) => {{
            $runtime.stop();
            let updated = update.map_or(Ok(()), crate::service_updates::run_self_update);
            $runtime.connect()?;
            updated?;
            $runtime.snapshot()
        }};
    }
    let snapshot = match service_id {
        "codex-win" => cycle!(core.codex),
        "hermes-win" => cycle!(core.hermes),
        "dsh-win" => cycle!(core.dsh),
        "claude-win" => cycle!(core.claude),
        "opencode-win" => cycle!(core.opencode),
        "antigravity-win" => cycle!(core.antigravity),
        // 未知 id 已被上面的 `acquire` 拒掉，这里只剩 albion。
        _ => cycle!(core.albion),
    };
    Ok(snapshot)
}

/// 维护门禁内的整服务重启，工作放在阻塞线程上，避免卡住 async 命令。
/// 失败时返回真实的连接错误；已在 `main.rs` 的 invoke handler 注册，服务页重启按钮调用。
#[tauri::command]
pub async fn restart_service(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<crate::codex::RuntimeSnapshot, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::restart_service(&core, &service_id)
    })
    .await
    .map_err(|_| "重启任务未正常完成，请重试".to_string())?
}

/// 「刷新模型」的薄壳：重读模型目录在阻塞线程上做。
#[tauri::command]
pub async fn refresh_models(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<crate::codex::RuntimeSnapshot, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::refresh_models(&core, &service_id)
    })
    .await
    .map_err(|_| "刷新模型的任务未正常完成，请重试".to_string())?
}

/// 一键更新的薄壳：受管切换与重启都在阻塞线程上做。
#[tauri::command]
pub async fn update_service(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<crate::codex::RuntimeSnapshot, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::update_service(&core, &service_id)
    })
    .await
    .map_err(|_| "更新任务未正常完成，请重试".to_string())?
}

/// 切换候选的薄壳：只有拥有受管 Layout 的成员可启用，逻辑在 `commands::services`。
#[tauri::command]
pub async fn apply_service_update(
    app: tauri::AppHandle,
    service_id: String,
    plan_id: String,
) -> Result<crate::codex::RuntimeSnapshot, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::apply_service_update(&core, &service_id, &plan_id)
    })
    .await
    .map_err(|_| "更新任务未正常完成，请重试".to_string())?
}

/// 回滚的薄壳：只有拥有受管 Layout 的成员可回滚，逻辑在 `commands::services`。
#[tauri::command]
pub async fn rollback_service_update(
    app: tauri::AppHandle,
    service_id: String,
) -> Result<crate::codex::RuntimeSnapshot, String> {
    let core = app.state::<Arc<crate::core::Core>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::commands::services::rollback_service_update(&core, &service_id)
    })
    .await
    .map_err(|_| "回滚任务未正常完成，请重试".to_string())?
}

pub(crate) fn inventory(core: &crate::core::Core) -> Vec<ServiceInfo> {
    MANAGED
        .iter()
        .filter_map(|(id, _)| detect(core, id).ok())
        .collect()
}

#[tauri::command]
pub fn service_inventory(app: tauri::AppHandle) -> Vec<ServiceInfo> {
    let core = app.state::<Arc<crate::core::Core>>();
    crate::commands::services::service_inventory(&core)
}

/// Header of the public development digest.
const DIGEST_HEADER: &str =
    "以下是同席项目的公共开发动态（可能不是最新，仅供了解），不是用户私聊内容。";

/// Builds the public development digest of recent project activity.
///
/// 只读开了「公开动态」的项目群里主脑发的进展摘要，绝不读私聊内容。失败关闭：
/// 读不到或没有内容一律返回空 String，调用方因此不会注入任何内容。
pub fn dev_digest(store: &crate::store::Store) -> String {
    store.shared_team_updates(8).map(|updates| digest_from_updates(&updates)).unwrap_or_default()
}

/// Keeps at most `limit` characters, never splitting a UTF-8 code point.
fn snippet(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// (项目名, 摘要)，最新的在前。
fn digest_from_updates(updates: &[(String, String)]) -> String {
    if updates.is_empty() {
        return String::new();
    }
    let mut lines = vec![DIGEST_HEADER.to_string()];
    for (project, content) in updates {
        lines.push(format!("项目 {project}：{}", snippet(content.trim(), 120)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(connection: &str, version: Option<&str>) -> crate::codex::RuntimeSnapshot {
        crate::codex::RuntimeSnapshot {
            revision: 0,
            connection: connection.into(),
            executable: None,
            version: version.map(str::to_owned),
            error: None,
            active: None,
            runs: Vec::new(),
            models: Vec::new(),
            default_model: None,
            default_effort: None,
        }
    }

    #[test]
    fn claude_counts_as_updated_only_when_disk_and_connection_versions_differ() {
        assert_eq!(claude_auto_updated(Some("2.1.296"), Some("2.1.301")), Some(true));
        assert_eq!(claude_auto_updated(Some("2.1.301"), Some("2.1.301")), Some(false));
        assert_eq!(claude_auto_updated(None, Some("2.1.301")), None);
    }

    #[test]
    fn hermes_keeps_installed_version_unknown() {
        let info = from_snapshot(
            "hermes-win",
            "Hermes",
            &snapshot("disconnected", None),
            (None, "unknown"),
        );
        assert_eq!(info.installed_version, None);
        assert_eq!(info.version_source, "unknown");
        assert_eq!(info.runtime_version, None);
        assert_eq!(info.update_state, "unchecked");
        assert!(!info.busy);
    }

    #[test]
    fn installed_metadata_wins_over_handshake_source() {
        let info = from_snapshot(
            "dsh-win",
            "DSH",
            &snapshot("disconnected", Some("9.9.9")),
            (Some("1.2.3".to_string()), "manifest"),
        );
        assert_eq!(info.installed_version.as_deref(), Some("1.2.3"));
        assert_eq!(info.version_source, "manifest");
        assert_eq!(info.runtime_version.as_deref(), Some("9.9.9"));

        let handshake = from_snapshot(
            "hermes-win",
            "Hermes",
            &snapshot("connecting", Some("0.1.0")),
            (None, "unknown"),
        );
        assert_eq!(handshake.installed_version, None);
        assert_eq!(handshake.version_source, "handshake");
        assert!(handshake.busy);
    }

    #[test]
    fn second_acquire_for_the_same_service_is_rejected() {
        let lock = MaintenanceLock::default();
        let _first = lock.register("codex-win", "check", false).unwrap();
        let error = lock.register("codex-win", "prepare", false).unwrap_err();
        assert!(error.contains("该服务正在维护"));
        assert!(error.contains("check"));
    }

    #[test]
    fn locks_on_different_services_do_not_conflict() {
        let lock = MaintenanceLock::default();
        let _codex = lock.register("codex-win", "check", false).unwrap();
        let _hermes = lock.register("hermes-win", "check", false).unwrap();
        assert_eq!(lock.inner.lock().unwrap().len(), 2);
    }

    #[test]
    fn busy_runtime_is_rejected_without_leaving_a_lock_behind() {
        let lock = MaintenanceLock::default();
        let error = lock.register("dsh-win", "check", true).unwrap_err();
        assert_eq!(error, "运行中，先等待或停止");
        assert!(lock.register("dsh-win", "check", false).is_ok());
    }

    #[test]
    fn dropping_the_guard_releases_the_lock() {
        let lock = MaintenanceLock::default();
        {
            let _guard = lock.register("albion-wsl", "prepare", false).unwrap();
            assert!(lock.register("albion-wsl", "check", false).is_err());
        }
        assert!(lock.register("albion-wsl", "check", false).is_ok());
    }

    #[test]
    fn unknown_service_id_is_rejected() {
        let error = ensure_managed("nope").unwrap_err();
        assert!(error.contains("未知服务"));
        assert!(update_blocker("nope").is_err());
        assert_eq!(ensure_managed("hermes-win").unwrap(), "Hermes");
    }

    #[test]
    fn every_managed_service_is_either_updatable_or_has_a_blocker_reason() {
        for (id, _) in MANAGED {
            let managed = crate::service_install::layout_for(id).is_some();
            match update_blocker(id) {
                Ok(reason) => assert!(!reason.trim().is_empty()),
                Err(_) => assert!(managed, "{id} 既没有受管布局，也没有一句说明"),
            }
        }
    }

    #[test]
    fn digest_lists_project_updates_newest_first() {
        assert_eq!(digest_from_updates(&[]), "");
        let digest = digest_from_updates(&[("同席".into(), "主脑 → Codex：修复登录".into()), ("阿尔比恩".into(), "Codex 交回任务 1a2b：做完了".into())]);
        assert!(digest.starts_with("以下是同席项目的公共开发动态"));
        assert_eq!(digest.lines().nth(1), Some("项目 同席：主脑 → Codex：修复登录"));
        assert_eq!(digest.lines().count(), 3);
    }
}
