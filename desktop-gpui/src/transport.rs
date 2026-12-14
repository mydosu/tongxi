//! 前端到后端只有这一条通道（照 src/transport.ts）：`invoke(命令名, 参数)` 拿 JSON，`listen(事件名, 处理函数)` 收推送。
//! 命令名、参数（camelCase）和返回 JSON 与 TS 里 invoke 的完全一致，页面代码只认这两个函数。
//!
//! 后端有三种接法，页面不用管是哪一种：
//! - Gateway：走同席桌面起的 HTTP 网关（POST /rpc/<cmd>、SSE /events?token=，Bearer 令牌），和手机网页同一条路。
//! - Snapshot：只读打开库副本（snapshot.rs），网关连不上时顶着看界面；写命令一律报错，不写库。
//! - CoreBackend：同一进程里直连 `tongxi_core::core::Core`，全部 133 条命令（含 14 条桌面专属命令）均可执行。

use std::{
    collections::HashMap,
    io::BufRead,
    rc::Rc,
    sync::{atomic::Ordering, mpsc::RecvTimeoutError, Arc},
    time::Duration,
};

use futures::{channel::mpsc, StreamExt};
use gpui_kit::{App, Global, Task};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tongxi_core::commands::{self, Caller, DispatchError};
use tongxi_core::core::Core;

pub type Result<T> = std::result::Result<T, String>;

/// 网关不放行、要在桌面进程里自己做的命令（_tmp/gpui/后端耦合摸底.md §3.2）。
pub const DESKTOP_ONLY: [&str; 14] = [
    "apply_service_update", "export_diagnostics", "open_agent_client", "open_in_cli", "paste_clipboard_files", "pick_folder",
    "prepare_service_update", "remote_gateway_status", "reset_remote_gateway_token", "reveal_file", "set_agent_default_model",
    "set_hud_bounds", "set_hud_enabled", "set_remote_gateway",
];

/// 前端 boot 里 listen 的事件（remote_gateway.rs 的 EVENTS），留作清单。
#[allow(dead_code)]
pub const EVENTS: [&str; 12] = [
    "codex-state", "hermes-state", "dsh-state", "claude-state", "opencode-state", "antigravity-state", "albion-state",
    "cli-handoffs", "cli-returned", "discussion-state", "brain-wrap-up", "brain-state",
];
/// 事件流断线又连上：断线期间的事件收不到了，交给页面重新取一遍完整状态（transport.ts 的 onRemoteReconnect）。
pub const RECONNECTED: &str = "__reconnected";

pub trait Backend: Send + Sync {
    fn call(&self, cmd: &str, args: &Value) -> Result<Value>;
    /// 在后台线程里一直收事件，收到就交给 send；断了自己重连。没有事件流的后端直接返回。
    fn stream_events(&self, send: &dyn Fn(String, Value));
    fn describe(&self) -> String;
    /// 是否放行 `DESKTOP_ONLY` 的 14 条桌面专属命令（仅进程内 `CoreBackend` 为 true）。
    fn supports_desktop_only(&self) -> bool {
        false
    }
}

// ---------------- 进程内核心 ----------------

pub struct CoreBackend {
    core: Arc<Core>,
}

impl CoreBackend {
    pub fn new(core: Arc<Core>) -> Self {
        Self { core }
    }
}

impl Backend for CoreBackend {
    fn call(&self, cmd: &str, args: &Value) -> Result<Value> {
        match commands::dispatch(&self.core, Caller::Desktop, cmd, args.clone()) {
            Ok(value) => Ok(value),
            Err(DispatchError::Unknown) => Err(format!("未知命令：{cmd}")),
            Err(DispatchError::Forbidden) => Err(format!("命令「{cmd}」禁止当前调用方执行")),
            Err(DispatchError::BadArgs(msg)) | Err(DispatchError::Failed(msg)) => Err(msg),
        }
    }

    fn stream_events(&self, send: &dyn Fn(String, Value)) {
        let sub = self.core.events.subscribe();
        while !self.core.shutdown.load(Ordering::SeqCst) {
            match sub.recv_timeout(Duration::from_millis(100)) {
                Ok(ev) => {
                    if let Ok(payload) = serde_json::from_str::<Value>(&ev.payload) {
                        send(ev.name.to_string(), payload);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn describe(&self) -> String {
        format!("进程内核心（{}）", self.core.directory.display())
    }

    fn supports_desktop_only(&self) -> bool {
        true
    }
}

// ---------------- 网关 ----------------

pub struct Gateway { base: String, token: String, agent: ureq::Agent }

impl Gateway {
    pub fn new(base: &str, token: String) -> Self {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).build();
        Self { base: base.trim_end_matches('/').to_string(), token, agent }
    }
}

impl Backend for Gateway {
    fn call(&self, cmd: &str, args: &Value) -> Result<Value> {
        let response = self.agent.post(&format!("{}/rpc/{cmd}", self.base))
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Content-Type", "application/json")
            .timeout(Duration::from_secs(120))
            .send_string(&args.to_string());
        match response {
            Ok(r) => {
                // 不用 into_string：它有 10 MB 上限，几千条的会话一次就超了。
                let mut body = String::new();
                std::io::Read::read_to_string(&mut r.into_reader(), &mut body).map_err(|e| format!("读取 {cmd} 的返回失败：{e}"))?;
                if body.is_empty() { Ok(Value::Null) } else { serde_json::from_str(&body).map_err(|e| format!("{cmd} 返回的不是 JSON：{e}")) }
            }
            // Tauri invoke 失败时抛的是字符串，网关把它放在 body 里；调用处直接拿去显示。
            Err(ureq::Error::Status(code, r)) => Err(r.into_string().ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("HTTP {code}"))),
            Err(_) => Err("连不上同席，请检查同席是否在运行".into()),
        }
    }

    fn stream_events(&self, send: &dyn Fn(String, Value)) {
        let mut dropped = false;
        loop {
            let url = format!("{}/events?token={}", self.base, self.token);
            if let Ok(response) = self.agent.get(&url).call() {
                if dropped { send(RECONNECTED.into(), Value::Null); }
                read_sse(response.into_reader(), send);
            }
            dropped = true;
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    fn describe(&self) -> String { format!("网关 {}", self.base) }
}

/// 一帧 SSE：`event: <名>` 加若干行 `data:`，空行结束；data 多行拼回换行（remote_gateway.rs 的 sse_frame 拆的）。
fn read_sse(reader: impl std::io::Read, send: &dyn Fn(String, Value)) {
    let (mut name, mut data) = (String::new(), Vec::<String>::new());
    for line in std::io::BufReader::new(reader).lines() {
        let Ok(line) = line else { return };
        if line.is_empty() {
            // 网关只发 JSON，坏包直接丢（ping 是注释行，不成帧）。
            if !name.is_empty() { if let Ok(payload) = serde_json::from_str(&data.join("\n")) { send(std::mem::take(&mut name), payload); } }
            name.clear();
            data.clear();
        } else if let Some(v) = line.strip_prefix("event:") {
            name = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("data:") {
            data.push(v.strip_prefix(' ').unwrap_or(v).to_string());
        }
    }
}

// ---------------- 页面用的两个函数 ----------------

struct Client { backend: Arc<dyn Backend>, listeners: HashMap<String, Vec<(u64, Rc<dyn Fn(&Value, &mut App)>)>>, next: u64 }
impl Global for Client {}

/// 启动时装好后端，并开一条后台线程收事件、转到前台分发给 listen 的处理函数。
pub fn install(backend: Arc<dyn Backend>, cx: &mut App) {
    cx.set_global(Client { backend: backend.clone(), listeners: HashMap::new(), next: 0 });
    let (tx, mut rx) = mpsc::unbounded::<(String, Value)>();
    std::thread::spawn(move || backend.stream_events(&|name, payload| { let _ = tx.unbounded_send((name, payload)); }));
    cx.spawn(async move |cx| {
        while let Some((name, payload)) = rx.next().await {
            let _ = cx.update(|cx| {
                let handlers: Vec<_> = cx.global::<Client>().listeners.get(&name).map(|l| l.iter().map(|(_, f)| f.clone()).collect()).unwrap_or_default();
                for handler in handlers { handler(&payload, cx); }
            });
        }
    }).detach();
}

pub fn describe(cx: &App) -> String { cx.global::<Client>().backend.describe() }

pub fn supports_desktop_only(cx: &App) -> bool {
    cx.global::<Client>().backend.supports_desktop_only()
}

/// 调一个后端命令，结果反序列化成 T。在后台线程跑，页面拿 Task 去 await。
pub fn invoke<T: DeserializeOwned + Send + 'static>(cx: &App, cmd: impl Into<String>, args: Value) -> Task<Result<T>> {
    let (backend, cmd) = (cx.global::<Client>().backend.clone(), cmd.into());
    cx.background_executor().spawn(async move {
        if !backend.supports_desktop_only() && DESKTOP_ONLY.contains(&cmd.as_str()) {
            return Err(format!("「{cmd}」是桌面专属功能，新桌面版还没做"));
        }
        let t = std::time::Instant::now();
        let result = backend.call(&cmd, &args).and_then(|v| serde_json::from_value(v).map_err(|e| format!("{cmd} 的返回解析失败：{e}")));
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        match &result { Err(e) => crate::log(format!("invoke {cmd} 失败 {ms:.0}ms：{e}")), Ok(_) if ms > 200.0 => crate::log(format!("invoke {cmd} {ms:.0}ms")), _ => {} }
        result
    })
}

/// 订阅后端事件；返回的 id 交给 unlisten 退订。
pub fn listen(cx: &mut App, event: &str, handler: impl Fn(&Value, &mut App) + 'static) -> u64 {
    let client = cx.global_mut::<Client>();
    client.next += 1;
    let id = client.next;
    client.listeners.entry(event.to_string()).or_default().push((id, Rc::new(handler)));
    id
}

#[allow(dead_code)] // 页面卸载时退订用；现在的页面常驻
pub fn unlisten(cx: &mut App, id: u64) {
    for list in cx.global_mut::<Client>().listeners.values_mut() { list.retain(|(i, _)| *i != id); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services_page::is_desktop_only_error;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Instant;
    use tongxi_core::events::EventBus;
    use tongxi_core::shell::NoopShell;
    use tongxi_core::web_assets::EmptyAssets;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tongxi-gpui-tr-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sse_frames_join_multiline_data_and_skip_pings() {
        let raw = ": ping\n\nevent: claude-state\ndata: {\"a\":\ndata: 1}\n\nevent: bad\ndata: {oops\n\n";
        let got = std::cell::RefCell::new(Vec::new());
        read_sse(raw.as_bytes(), &|n, v| got.borrow_mut().push((n, v)));
        let got = got.into_inner();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "claude-state");
        assert_eq!(got[0].1["a"], 1);
    }

    #[test]
    fn core_backend_dispatches_regular_and_desktop_only_commands() {
        let dir = temp_dir("dispatch");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();
        tongxi_core::remote_gateway::init(&core, EmptyAssets::new()).unwrap();
        let backend = CoreBackend::new(core.clone());

        assert!(backend.supports_desktop_only());
        assert!(backend.describe().starts_with("进程内核心"));

        let info = backend.call("app_info", &Value::Null).unwrap();
        assert_eq!(info["milestone"], 7);
        assert!(backend.call("list_agents", &json!({})).unwrap().is_array());
        assert!(backend
            .call("list_conversations", &json!({ "search": "", "archived": false }))
            .unwrap()
            .is_array());

        // 全部 14 条桌面专属命令均在核心命令表内登记，不再被 DESKTOP_ONLY 桩拦截。
        for cmd in DESKTOP_ONLY {
            assert!(
                commands::meta(cmd).is_some(),
                "{cmd} missing from single command table"
            );
        }

        let gw = backend.call("remote_gateway_status", &json!({})).unwrap();
        assert_eq!(gw["enabled"], false);
        let toggled = backend
            .call("set_remote_gateway", &json!({ "enabled": false }))
            .unwrap();
        assert_eq!(toggled["enabled"], false);
        let reset = backend.call("reset_remote_gateway_token", &json!({})).unwrap();
        assert_eq!(reset["enabled"], false);

        let diag = backend.call("export_diagnostics", &json!({})).unwrap();
        let diag_path = diag.as_str().unwrap();
        assert!(std::path::Path::new(diag_path).exists());

        // NoopShell 的 HUD 返回壳层不支持错误，而非 transport 层的 DESKTOP_ONLY 未接入桩错误。
        let hud_err = backend
            .call("set_hud_enabled", &json!({ "enabled": true }))
            .unwrap_err();
        assert!(!is_desktop_only_error(&hud_err), "unexpected stub error: {hud_err}");

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn core_backend_streams_events_and_stops_on_shutdown() {
        let dir = temp_dir("stream");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();
        let backend = Arc::new(CoreBackend::new(core.clone()));

        let received = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let recv_clone = Arc::clone(&received);
        let backend_clone = Arc::clone(&backend);
        let thread = std::thread::spawn(move || {
            backend_clone.stream_events(&|name, payload| {
                recv_clone.lock().unwrap().push((name, payload));
            });
        });

        // 等订阅注册完成。
        std::thread::sleep(Duration::from_millis(30));
        core.events.emit("brain-state", "room-99");
        core.events.notify_state("codex-state");

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let len = received.lock().unwrap().len();
            if len >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let items = received.lock().unwrap().clone();
        assert!(
            items.iter().any(|(n, v)| n == "brain-state" && v == &json!("room-99")),
            "missing brain-state in {items:?}"
        );
        assert!(
            items.iter().any(|(n, v)| n == "codex-state" && v.is_null()),
            "missing codex-state null notification in {items:?}"
        );

        let shutdown_start = Instant::now();
        core.shutdown();
        thread.join().unwrap();
        assert!(shutdown_start.elapsed() < Duration::from_secs(2));
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }
}
