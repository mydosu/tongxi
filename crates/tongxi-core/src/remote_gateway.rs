//! 手机遥控网关：只绑 Tailscale 地址，Bearer token 鉴权，`POST /rpc/<command>` 走统一命令表，
//! `GET /events` 订阅 `EventBus` 推 SSE，其余 GET 走 `AssetProvider` 返回前端静态资源。
//!
//! 手机上跑的是同一份前端，所以桌面版能做的事手机上也要能做：前端 invoke 的命令除桌面专属的
//! 那几个（系统对话框、资源管理器、本机程序、桌面窗口 / HUD、桌面剪贴板，以及网关自身的开关与
//! 令牌）外全部放行。桌面专属的那些在前端按 `isRemote` 把入口藏起来，用户看不到也点不到。
use crate::commands::{Caller, DispatchError, MAX_BODY};
use crate::core::Core;
use crate::store::Store;
use crate::web_assets::AssetProvider;
use flate2::{write::GzEncoder, Compression};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

/// 自动选端口从这里往上找。要低于 WSL mirrored 网络的预留段：它默认整段占走 44620–48715，被占时再往下让（见过 37795）。
const PORT: u16 = 17680;
const AUTO_PORTS: u16 = 200;
/// 4.0.7 及以前的端口，落在上面那段里，WSL 先启动就绑不上；能绑就顺带听着，已配对的手机不用重配。
const LEGACY_PORT: u16 = 47680;
const ENABLED_KEY: &str = "remote_gateway_enabled";
const TOKEN_KEY: &str = "remote_gateway_token";
/// 用户手动填的端口，空着就是自动。
const PORT_KEY: &str = "remote_gateway_port";
/// 自动选中的端口，选中后一直用它。
const AUTO_PORT_KEY: &str = "remote_gateway_auto_port";
const RETRY_EVERY: Duration = Duration::from_secs(5);

/// 测试版要和正在跑的正式版并存时，用 AGENT_HUB_GATEWAY_PORT 指定端口，盖过界面上填的。
fn env_port() -> Option<u16> {
    std::env::var("AGENT_HUB_GATEWAY_PORT").ok()?.parse().ok()
}

fn meta_port(store: &Mutex<Store>, key: &str) -> Option<u16> {
    meta_get(store, key)?.parse().ok()
}

/// 依次试，绑上第一个可用的；全不行就报第一个的原因。
fn bind_first(ip: Ipv4Addr, ports: impl IntoIterator<Item = u16>) -> Result<TcpListener, String> {
    let mut failure = None;
    for port in ports {
        match TcpListener::bind((ip, port)) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                failure.get_or_insert(format!(
                    "端口 {port} 被别的程序占用，正在自动重试；一直不行就换个端口，或留空点「保存」重新找一个"
                ));
            }
            Err(e) => {
                failure.get_or_insert(format!("绑定 {ip}:{port} 失败：{e}"));
            }
        }
    }
    Err(failure.unwrap_or_default())
}

/// 手机里存的链接要长期有效：自动只在第一次找端口，选中后就固定用它，被占也只重试、不悄悄换。
fn open_listeners(store: &Mutex<Store>, ip: Ipv4Addr) -> Result<Vec<TcpListener>, String> {
    if let Some(port) = env_port().or_else(|| meta_port(store, PORT_KEY)) {
        return Ok(vec![bind_first(ip, [port])?]);
    }
    let listener = match meta_port(store, AUTO_PORT_KEY) {
        Some(port) => bind_first(ip, [port])?,
        None => {
            let listener = bind_first(ip, PORT..PORT + AUTO_PORTS)?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            meta_set(store, AUTO_PORT_KEY, &port.to_string())?;
            listener
        }
    };
    Ok(std::iter::once(listener)
        .chain(TcpListener::bind((ip, LEGACY_PORT)).ok())
        .collect())
}

const MAX_EVENT_CLIENTS: usize = 16;
const PING_EVERY: Duration = Duration::from_secs(15);

/// 前端 boot 里 listen 的全部事件（七个 harness 的 `<key>-state` 加五个公共事件，故意排除 `hud:active`）。
const EVENTS: &[&str] = &[
    "codex-state",
    "hermes-state",
    "dsh-state",
    "claude-state",
    "opencode-state",
    "antigravity-state",
    "albion-state",
    "cli-handoffs",
    "cli-returned",
    "discussion-state",
    "brain-wrap-up",
    "brain-state",
];

#[derive(Default)]
struct Running {
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
    front: Vec<JoinHandle<()>>,
    address: Option<SocketAddr>,
    error: Option<String>,
}

struct Client {
    id: u64,
    tx: SyncSender<Arc<str>>,
    alive: Arc<AtomicBool>,
}

/// SSE 广播：每条连接一个有界 channel，写不进去（满了/断了）就摘掉。
#[derive(Default)]
struct Events {
    next: AtomicU64,
    clients: Mutex<Vec<Client>>,
    /// 对外一侧的 socket（见 `forward`）：close_all 直接 shutdown 它们，对端才会收到 FIN。
    conns: Mutex<Vec<(u64, TcpStream)>>,
}

impl Events {
    fn subscribe(&self) -> Option<(u64, std::sync::mpsc::Receiver<Arc<str>>, Arc<AtomicBool>)> {
        let mut clients = self.clients.lock().ok()?;
        if clients.len() >= MAX_EVENT_CLIENTS {
            return None;
        }
        let (tx, rx) = sync_channel(256);
        let (id, alive) = (
            self.next.fetch_add(1, Ordering::SeqCst),
            Arc::new(AtomicBool::new(true)),
        );
        clients.push(Client {
            id,
            tx,
            alive: alive.clone(),
        });
        Some((id, rx, alive))
    }

    fn broadcast(&self, frame: &str) {
        let Ok(mut clients) = self.clients.lock() else {
            return;
        };
        if clients.is_empty() {
            return;
        }
        let frame: Arc<str> = frame.into();
        clients.retain(|client| client.tx.try_send(frame.clone()).is_ok());
    }

    fn remove(&self, id: u64) {
        if let Ok(mut clients) = self.clients.lock() {
            clients.retain(|client| client.id != id);
        }
    }

    /// 网关关闭或换令牌：已有连接立刻作废（连接线程见 alive=false 就停写并收线）。
    fn close_all(&self) {
        if let Ok(mut clients) = self.clients.lock() {
            for client in clients.drain(..) {
                client.alive.store(false, Ordering::SeqCst);
            }
        }
        if let Ok(mut conns) = self.conns.lock() {
            for (_, conn) in conns.drain(..) {
                let _ = conn.shutdown(Shutdown::Both);
            }
        }
    }
}

/// tiny_http 的连接线程在 upgrade 之后仍握着底层 socket 去等下一个请求，丢掉 upgrade 出来的流并不会关连接，
/// 对端收不到 FIN；它也不给 TcpStream。所以对外监听的是我们自己的 listener，字节转发给回环上的 tiny_http，
/// 要断就 shutdown 对外这一端。
/// shortcut: 连接断开清理靠 forward 收尾，没做空闲超时，真有慢连接堆积时再加。
fn serve_front(
    listener: TcpListener,
    backend: SocketAddr,
    stop: Arc<AtomicBool>,
    events: Arc<Events>,
) -> JoinHandle<()> {
    let _ = listener.set_nonblocking(true);
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((client, _)) => {
                    let events = events.clone();
                    std::thread::spawn(move || forward(client, backend, &events));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Err(_) => break,
            }
        }
    })
}

fn forward(client: TcpStream, backend: SocketAddr, events: &Events) {
    let _ = client.set_nonblocking(false);
    let Ok(server) = TcpStream::connect(backend) else {
        return;
    };
    let (Ok(mut client_in), Ok(mut client_out), Ok(mut server_in), Ok(mut server_out), Ok(tracked)) = (
        client.try_clone(),
        client.try_clone(),
        server.try_clone(),
        server.try_clone(),
        client.try_clone(),
    ) else {
        return;
    };
    let id = events.next.fetch_add(1, Ordering::SeqCst);
    match events.conns.lock() {
        Ok(mut conns) => conns.push((id, tracked)),
        Err(_) => return,
    }
    let upstream = std::thread::spawn(move || {
        let _ = std::io::copy(&mut client_in, &mut server_out);
        // 只把 EOF 传给后端；客户端半关写端后响应还要回，读端由下行收尾。
        let _ = server_out.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut server_in, &mut client_out);
    let _ = client.shutdown(Shutdown::Both);
    let _ = server.shutdown(Shutdown::Both);
    let _ = upstream.join();
    if let Ok(mut conns) = events.conns.lock() {
        conns.retain(|(conn_id, _)| *conn_id != id);
    }
}

/// 一帧 SSE：`event: <名>` 加若干行 `data:`；payload 里的换行拆成多行 data，保证不破帧。
fn sse_frame(name: &str, payload: &str) -> String {
    let mut frame = format!("event: {name}\n");
    for line in payload.split('\n') {
        frame.push_str("data: ");
        frame.push_str(line.trim_end_matches('\r'));
        frame.push('\n');
    }
    frame.push('\n');
    frame
}

fn query_token(url: &str) -> Option<&str> {
    url.split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
}

#[derive(Clone)]
pub struct Gateway(Arc<GatewayInner>);

struct GatewayInner {
    core: Weak<Core>,
    assets: Arc<dyn AssetProvider>,
    events: Arc<Events>,
    token: Arc<Mutex<String>>,
    shutdown: Arc<AtomicBool>,
    sse_thread: Mutex<Option<JoinHandle<()>>>,
    running: Mutex<Running>,
    /// 开关与自动重试互斥，免得刚关掉又被重试拉起来。
    switch: Mutex<()>,
}

#[derive(Serialize)]
pub struct GatewayStatus {
    pub enabled: bool,
    pub running: bool,
    /// 绑定地址 `100.x.y.z:17680`。
    pub address: Option<String>,
    /// 带 token 的完整访问地址；只在服务运行时给。
    pub url: Option<String>,
    /// 启用了却没跑起来的原因。
    pub error: Option<String>,
    /// 用户手动填的端口；None 是自动。
    pub port: Option<u16>,
}

/// 100.64.0.0/10（Tailscale 的 CGNAT 段）。
fn in_tailscale_range(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && b & 0xC0 == 64
}

/// 取 `tailscale ip -4` 输出的第一行，必须落在 Tailscale 段内。
fn parse_tailscale_ip(output: &str) -> Result<Ipv4Addr, String> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or("tailscale 没有返回 IPv4 地址，请确认已登录")?;
    let ip: Ipv4Addr = line.parse().map_err(|_| "tailscale 返回的不是 IPv4 地址")?;
    if in_tailscale_range(ip) {
        Ok(ip)
    } else {
        Err("tailscale 返回的地址不在 100.64.0.0/10 内".into())
    }
}

fn tailscale_ip() -> Result<Ipv4Addr, String> {
    let mut last = String::from("找不到 tailscale 命令，请确认已安装并登录");
    for program in ["tailscale", r"C:\Program Files\Tailscale\tailscale.exe"] {
        let mut command = Command::new(program);
        command.args(["ip", "-4"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        match command.output() {
            Ok(output) if output.status.success() => {
                return parse_tailscale_ip(&String::from_utf8_lossy(&output.stdout))
            }
            Ok(_) => last = "tailscale 未运行或未登录".into(),
            Err(_) => {}
        }
    }
    Err(last)
}

fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "系统随机数不可用")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `Authorization: Bearer <token>`，常量时间比较。
fn bearer_ok(header: Option<&str>, token: &str) -> bool {
    let Some(given) = header.and_then(|value| value.strip_prefix("Bearer ")) else {
        return false;
    };
    token_eq(given.trim(), token)
}

fn token_eq(given: &str, token: &str) -> bool {
    let (given, token) = (given.as_bytes(), token.as_bytes());
    // token 定长，长度不同直接不等；等长时逐字节异或累加，耗时与内容无关。
    given.len() == token.len()
        && given
            .iter()
            .zip(token)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn meta_get(store: &Mutex<Store>, key: &str) -> Option<String> {
    let store = store.lock().ok()?;
    store
        .connection
        .query_row("SELECT value FROM metadata WHERE key=?1", [key], |row| row.get(0))
        .ok()
}

fn meta_set(store: &Mutex<Store>, key: &str, value: &str) -> Result<(), String> {
    let store = store.lock().map_err(|_| "本地数据暂不可用")?;
    store
        .connection
        .execute(
            "INSERT INTO metadata(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=?2",
            [key, value],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn reply(request: Request, status: u16, content_type: &str, body: Vec<u8>) {
    reply_with(request, status, content_type, body, "no-store", Compression::fast());
}

/// vite 打出来的 `assets/名字-哈希.扩展名` 内容跟文件名绑定、永不变，可以长缓存；index.html 等其余每次都问一遍。
fn cache_policy(path: &str) -> &'static str {
    if path.starts_with("/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// 文本类（脚本、样式、JSON、SVG）压了才有收益；图片、字体本身已压缩。
fn compressible(content_type: &str) -> bool {
    content_type.starts_with("text/")
        || ["json", "javascript", "svg", "xml"]
            .iter()
            .any(|kind| content_type.contains(kind))
}

fn gzip(body: &[u8], level: Compression) -> Option<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(body.len() / 3), level);
    encoder.write_all(body).ok()?;
    encoder.finish().ok()
}

/// 手机经 Tailscale（可能走中继）下载，整包 JSON 动辄几百 KB 到一两 MB：对方接受 gzip 就压。
fn reply_with(
    request: Request,
    status: u16,
    content_type: &str,
    body: Vec<u8>,
    cache: &str,
    level: Compression,
) {
    let accepts_gzip = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("Accept-Encoding") && h.value.as_str().contains("gzip"));
    let packed = if accepts_gzip && body.len() >= 1024 && compressible(content_type) {
        gzip(&body, level)
    } else {
        None
    };
    let mut headers = vec![
        ("Content-Type", content_type),
        ("Cache-Control", cache),
        ("X-Content-Type-Options", "nosniff"),
    ];
    let body = match packed {
        Some(packed) => {
            headers.extend([("Content-Encoding", "gzip"), ("Vary", "Accept-Encoding")]);
            packed
        }
        None => body,
    };
    let mut response = Response::from_data(body).with_status_code(status);
    for (name, value) in headers {
        if let Ok(header) = Header::from_bytes(name, value) {
            response.add_header(header);
        }
    }
    let _ = request.respond(response);
}

fn reply_text(request: Request, status: u16, text: &str) {
    reply(
        request,
        status,
        "text/plain; charset=utf-8",
        text.as_bytes().to_vec(),
    );
}

/// SSE：用 upgrade 拿到原始连接自己写帧（tiny_http 的分块响应会缓冲，实时事件出不去）。
fn serve_events(events: &Events, request: Request) {
    let Some((id, rx, alive)) = events.subscribe() else {
        return reply_text(request, 503, "实时连接过多");
    };
    let mut head = Response::empty(200);
    for (name, value) in [
        ("Content-Type", "text/event-stream"),
        ("Cache-Control", "no-store"),
        ("X-Accel-Buffering", "no"),
    ] {
        if let Ok(header) = Header::from_bytes(name, value) {
            head.add_header(header);
        }
    }
    let mut stream = request.upgrade("sse", head);
    let mut send = |frame: &str| {
        stream
            .write_all(frame.as_bytes())
            .and_then(|_| stream.flush())
            .is_ok()
    };
    let mut open = send(": connected\n\n");
    while open && alive.load(Ordering::SeqCst) {
        open = match rx.recv_timeout(PING_EVERY) {
            Ok(frame) => alive.load(Ordering::SeqCst) && send(&frame),
            Err(RecvTimeoutError::Timeout) => send(": ping\n\n"),
            Err(RecvTimeoutError::Disconnected) => false,
        };
    }
    events.remove(id);
}

fn handle(
    core: &Weak<Core>,
    assets: &dyn AssetProvider,
    token: &Mutex<String>,
    events: &Events,
    mut request: Request,
) {
    let url = request.url().to_owned();
    let path = url.split('?').next().unwrap_or("/").to_owned();
    if let Some(command) = path.strip_prefix("/rpc/") {
        if *request.method() != Method::Post {
            return reply_text(request, 405, "只接受 POST");
        }
        let authorization = request
            .headers()
            .iter()
            .find(|h| h.field.equiv("Authorization"))
            .map(|h| h.value.to_string());
        let valid = token
            .lock()
            .map(|token| bearer_ok(authorization.as_deref(), &token))
            .unwrap_or(false);
        if !valid {
            return reply_text(request, 401, "未授权");
        }
        let limit = crate::commands::meta(command).map_or(MAX_BODY, |m| m.max_body);
        let mut body = String::new();
        if request
            .as_reader()
            .take(limit + 1)
            .read_to_string(&mut body)
            .is_err()
        {
            return reply_text(request, 400, "请求体读取失败");
        }
        if body.len() as u64 > limit {
            return reply_text(request, 413, "请求体过大");
        }
        let args = if body.trim().is_empty() {
            Ok(Value::Object(Default::default()))
        } else {
            serde_json::from_str::<Value>(&body)
                .map_err(|e| DispatchError::BadArgs(format!("请求体不是 JSON：{e}")))
        };
        let Some(core) = core.upgrade() else {
            return reply_text(request, 503, "后端已关闭");
        };
        let result = args.and_then(|args| {
            crate::commands::dispatch(&core, Caller::RemoteGateway, command, args)
        });
        return match result {
            Ok(value) => reply(request, 200, "application/json", value.to_string().into_bytes()),
            Err(DispatchError::Unknown | DispatchError::Forbidden) => {
                reply_text(request, 403, "该命令不允许远程调用")
            }
            Err(DispatchError::BadArgs(message)) => reply_text(request, 400, &message),
            Err(DispatchError::Failed(message)) => reply_text(request, 500, &message),
        };
    }
    if *request.method() != Method::Get {
        return reply_text(request, 405, "只接受 GET");
    }
    if path == "/events" {
        let valid = query_token(&url)
            .zip(token.lock().ok())
            .is_some_and(|(given, token)| token_eq(given, &token));
        if !valid {
            return reply_text(request, 401, "未授权");
        }
        return serve_events(events, request);
    }
    // 页面本身不含数据，静态资源不鉴权；资源表是打包时固定的，这里只挡掉路径穿越。
    if path.contains("..") || path.contains('\\') {
        return reply_text(request, 400, "路径无效");
    }
    let cache = cache_policy(&path);
    match assets.get(&path) {
        Some(asset) => reply_with(
            request,
            200,
            asset.mime_type,
            asset.bytes.into_owned(),
            cache,
            Compression::default(),
        ),
        None => reply_text(request, 404, "没有这个页面"),
    }
}

impl Gateway {
    pub fn stop(&self) {
        self.0.events.close_all();
        let (front, thread) = {
            let Ok(mut running) = self.0.running.lock() else {
                return;
            };
            if let Some(stop) = running.stop.take() {
                stop.store(true, Ordering::SeqCst);
            }
            running.address = None;
            (std::mem::take(&mut running.front), running.thread.take())
        };
        for handle in front.into_iter().chain(thread) {
            let _ = handle.join();
        }
        if self.0.shutdown.load(Ordering::SeqCst) {
            if let Ok(mut sse) = self.0.sse_thread.lock() {
                if let Some(handle) = sse.take() {
                    let _ = handle.join();
                }
            }
        }
    }

    /// 起服务；失败只记原因，不算命令错误。
    fn start(&self) {
        self.stop();
        let result = tailscale_ip().and_then(|ip| {
            let core = self.0.core.upgrade().ok_or("后端已关闭")?;
            let listeners = open_listeners(&core.store, ip)?;
            let address = listeners[0].local_addr().map_err(|e| e.to_string())?;
            let server =
                Server::http("127.0.0.1:0").map_err(|e| format!("起内部服务失败：{e}"))?;
            let backend = server.server_addr().to_ip().ok_or("内部服务地址无效")?;
            Ok((address, listeners, server, backend))
        });
        let Ok(mut running) = self.0.running.lock() else {
            return;
        };
        match result {
            Err(reason) => running.error = Some(reason),
            Ok((address, listeners, server, backend)) => {
                let stop = Arc::new(AtomicBool::new(false));
                let (flag, core, assets, token, events) = (
                    stop.clone(),
                    self.0.core.clone(),
                    self.0.assets.clone(),
                    self.0.token.clone(),
                    self.0.events.clone(),
                );
                running.front = listeners
                    .into_iter()
                    .map(|listener| serve_front(listener, backend, stop.clone(), events.clone()))
                    .collect();
                running.thread = Some(std::thread::spawn(move || {
                    while !flag.load(Ordering::SeqCst) {
                        match server.recv_timeout(Duration::from_millis(300)) {
                            Ok(Some(request)) => {
                                let (core, assets, token, events) = (
                                    core.clone(),
                                    assets.clone(),
                                    token.clone(),
                                    events.clone(),
                                );
                                std::thread::spawn(move || {
                                    handle(&core, &*assets, &token, &events, request)
                                });
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                }));
                running.stop = Some(stop);
                running.address = Some(address);
                running.error = None;
            }
        }
    }

    pub fn status(&self) -> GatewayStatus {
        let running = self.0.running.lock().ok();
        let address = running.as_ref().and_then(|r| r.address);
        let token = self.0.token.lock().map(|t| t.clone()).unwrap_or_default();
        let core = self.0.core.upgrade();
        let enabled = core.as_ref().and_then(|core| meta_get(&core.store, ENABLED_KEY)).as_deref() == Some("1");
        let port = core.and_then(|core| meta_port(&core.store, PORT_KEY));
        GatewayStatus {
            enabled,
            running: address.is_some(),
            address: address.map(|a| a.to_string()),
            url: address.map(|a| format!("http://{a}/?token={token}")),
            error: running.and_then(|r| r.error.clone()),
            port,
        }
    }

    /// 开着却没跑起来（多半是同席比 Tailscale 先启动）就再试一次。
    fn retry(&self) {
        let Ok(_switch) = self.0.switch.lock() else {
            return;
        };
        let status = self.status();
        if status.enabled && !status.running && !self.0.shutdown.load(Ordering::SeqCst) {
            self.start();
        }
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<GatewayStatus, String> {
        let _switch = self.0.switch.lock().map_err(|_| "远程网关暂不可用")?;
        let core = self.0.core.upgrade().ok_or("后端已关闭")?;
        meta_set(&core.store, ENABLED_KEY, if enabled { "1" } else { "0" })?;
        if enabled {
            self.start();
        } else {
            self.stop();
            if let Ok(mut running) = self.0.running.lock() {
                running.error = None;
            }
        }
        Ok(self.status())
    }

    /// 换端口：None 是自动。设置没变又跑得好好的就不动，免得误点保存把手机里的链接弄失效。
    pub fn set_port(&self, port: Option<u16>) -> Result<GatewayStatus, String> {
        if port == Some(0) {
            return Err("端口要在 1–65535 之间".into());
        }
        let _switch = self.0.switch.lock().map_err(|_| "远程网关暂不可用")?;
        let before = self.status();
        if before.running && before.port == port {
            return Ok(before);
        }
        let core = self.0.core.upgrade().ok_or("后端已关闭")?;
        meta_set(&core.store, PORT_KEY, &port.map(|port| port.to_string()).unwrap_or_default())?;
        meta_set(&core.store, AUTO_PORT_KEY, "")?;
        if before.enabled {
            self.start();
        }
        Ok(self.status())
    }

    pub fn reset_token(&self) -> Result<GatewayStatus, String> {
        let core = self.0.core.upgrade().ok_or("后端已关闭")?;
        let token = new_token()?;
        meta_set(&core.store, TOKEN_KEY, &token)?;
        *self.0.token.lock().map_err(|_| "token 暂不可用")? = token;
        self.0.events.close_all();
        Ok(self.status())
    }
}

/// 应用启动时调用：准备 token、把 EventBus 挂进 SSE 广播、已启用就起服务，并注册进 `core.gateway`。
pub fn init(core: &Arc<Core>, assets: Arc<dyn AssetProvider>) -> Result<Gateway, String> {
    let token = match meta_get(&core.store, TOKEN_KEY) {
        Some(token) if !token.is_empty() => token,
        _ => {
            let token = new_token()?;
            meta_set(&core.store, TOKEN_KEY, &token)?;
            token
        }
    };
    let events = Arc::new(Events::default());
    let sub = core.events.subscribe();
    let shutdown = Arc::clone(&core.shutdown);
    let sse_events = Arc::clone(&events);
    let sse_shutdown = Arc::clone(&shutdown);
    // 状态事件在源头（EventBus）已经按 100ms 合并、不带快照，这里只筛前端订阅的 12 个事件原样转发。
    let sse_thread = std::thread::spawn(move || {
        while !sse_shutdown.load(Ordering::SeqCst) {
            match sub.recv_timeout(Duration::from_millis(100)) {
                Ok(ev) if EVENTS.contains(&ev.name) => {
                    sse_events.broadcast(&sse_frame(ev.name, &ev.payload));
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    let gateway = Gateway(Arc::new(GatewayInner {
        core: Arc::downgrade(core),
        assets,
        events,
        token: Arc::new(Mutex::new(token)),
        shutdown,
        sse_thread: Mutex::new(Some(sse_thread)),
        running: Mutex::new(Running::default()),
        switch: Mutex::new(()),
    }));
    core.gateway
        .set(gateway.clone())
        .map_err(|_| "远程网关已初始化".to_string())?;
    if meta_get(&core.store, ENABLED_KEY).as_deref() == Some("1") {
        gateway.start();
    }
    let inner = Arc::downgrade(&gateway.0);
    std::thread::spawn(move || loop {
        std::thread::sleep(RETRY_EVERY);
        let Some(inner) = inner.upgrade() else {
            break;
        };
        Gateway(inner).retry();
    });
    Ok(gateway)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{entries, meta, Access, MAX_LARGE_BODY};
    use crate::events::EventBus;
    use crate::shell::NoopShell;
    use crate::web_assets::{Asset, EmptyAssets};
    use std::borrow::Cow;
    use std::collections::HashSet;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tongxi-gateway-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bearer_compares_exact_token() {
        assert!(bearer_ok(Some("Bearer abc123"), "abc123"));
        assert!(!bearer_ok(Some("Bearer abc124"), "abc123"));
        assert!(!bearer_ok(Some("Bearer abc12"), "abc123"));
        assert!(!bearer_ok(Some("abc123"), "abc123"));
        assert!(!bearer_ok(None, "abc123"));
    }

    /// 手机要能做桌面上的全部事：读写命令由单一命令表统一放行，只有桌面专属的 15 条与未知命令被拒绝。
    #[test]
    fn whitelist_opens_desktop_commands_and_rejects_only_desktop_only_ones() {
        for command in [
            "connect_codex",
            "connect_hermes",
            "connect_dsh",
            "connect_claude",
            "connect_opencode",
            "connect_antigravity",
            "connect_albion",
            "disconnect_codex",
            "disconnect_dsh",
            "add_background",
            "remove_background",
            "set_background_mode",
            "set_background_focus",
            "rename_conversation",
            "archive_conversation",
            "delete_conversation",
            "remove_conversation_item",
            "update_group_members",
            "rename_agent",
            "leader_name",
            "set_own_avatar",
            "set_agent_avatar",
            "set_conversation_order",
            "attach_native_session",
            "set_session_cwd",
            "set_session_settings",
            "set_session_profile",
            "reclaim_cli_session",
            "share_project_agent_message",
            "register_project",
            "release_project",
            "bind_project",
            "set_project_summary",
            "set_project_coordinator",
            "add_project_seat",
            "remove_project_seat",
            "rename_project_seat",
            "set_project_permission",
            "set_project_accept",
            "cancel_project_request",
            "remove_brain_items",
            "brain_watch_action",
            "set_project_grants",
            "set_project_spend_cap",
            "bind_project_sessions",
            "clear_project_chat",
            "save_companion",
            "test_companion",
            "install_agent",
            "setup_agent",
            "restart_service",
            "refresh_models",
            "update_service",
            "rollback_service_update",
            "apply_app_update",
            "set_default_workspace",
            "set_hermes_profile",
        ] {
            assert_eq!(
                meta(command).map(|entry| entry.access),
                Some(Access::Write),
                "{command} 要在单一命令表标为 Access::Write"
            );
        }
        for command in [
            "native_sessions",
            "project_session_bindings",
            "default_workspace",
            "hermes_profiles",
            "companion_config",
            "scan_agents",
            "service_inventory",
            "check_service_update",
            "service_update_status",
            "check_app_update",
            "list_conversations",
            "dsh_status",
            "background_image",
        ] {
            assert_eq!(
                meta(command).map(|entry| entry.access),
                Some(Access::Read),
                "{command} 要在单一命令表标为 Access::Read"
            );
        }
        // 桌面专属：系统对话框 / 资源管理器 / 本机程序 / 桌面窗口与 HUD / 桌面剪贴板，以及网关自身的开关与令牌。
        for command in [
            "pick_folder",
            "reveal_file",
            "paste_clipboard_files",
            "open_agent_client",
            "open_in_cli",
            "set_hud_enabled",
            "set_hud_bounds",
            "export_diagnostics",
            "remote_gateway_status",
            "set_remote_gateway",
            "set_remote_gateway_port",
            "reset_remote_gateway_token",
            "set_agent_default_model",
        ] {
            assert_eq!(
                meta(command).map(|entry| entry.access),
                Some(Access::DesktopOnly),
                "{command} 是桌面专属，必须标为 DesktopOnly"
            );
        }
        assert!(meta("nope").is_none(), "未知命令仍然拒绝");

        assert_eq!(meta("add_background").unwrap().max_body, MAX_LARGE_BODY);
        assert_eq!(meta("stage_attachment").unwrap().max_body, MAX_LARGE_BODY);
        assert_eq!(meta("set_own_avatar").unwrap().max_body, MAX_BODY);
    }

    /// 单一命令表全表一致性：135 条无重名（33 Read + 87 Write + 15 DesktopOnly），全部 DesktopOnly 经 RemoteGateway 必返回 Forbidden。
    #[test]
    fn single_command_table_matches_gateway_policy_and_forbids_all_desktop_only() {
        let dir = temp_dir("policy");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();
        let mut seen = HashSet::new();
        let (mut read, mut write, mut desktop_only) = (0usize, 0usize, 0usize);
        for entry in entries() {
            assert!(seen.insert(entry.name), "{} 在命令表里重复了", entry.name);
            match entry.access {
                Access::Read => read += 1,
                Access::Write => write += 1,
                Access::DesktopOnly => {
                    desktop_only += 1;
                    assert_eq!(
                        crate::commands::dispatch(&core, Caller::RemoteGateway, entry.name, Value::Null),
                        Err(DispatchError::Forbidden),
                        "{} 不允许远程调用",
                        entry.name
                    );
                }
            }
        }
        assert_eq!(seen.len(), 135);
        assert_eq!(read, 33);
        assert_eq!(write, 87);
        assert_eq!(desktop_only, 15);
        assert_eq!(
            crate::commands::dispatch(&core, Caller::RemoteGateway, "unknown_cmd", Value::Null),
            Err(DispatchError::Unknown)
        );
        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hashed_assets_cache_forever_and_pages_revalidate() {
        assert!(cache_policy("/assets/index-BPXGmM66.js").contains("immutable"));
        assert!(cache_policy("/assets/KaTeX_Main-Regular-B22Nviop.woff2").contains("immutable"));
        for page in ["/", "/index.html", "/favicon.ico"] {
            assert_eq!(
                cache_policy(page),
                "no-cache",
                "{page} 不能长缓存，否则发新版后手机还在用旧页面"
            );
        }
    }

    #[test]
    fn gzip_only_text_and_round_trips() {
        assert!(
            compressible("application/json")
                && compressible("text/javascript")
                && compressible("text/css")
                && compressible("image/svg+xml")
        );
        assert!(
            !compressible("font/woff2")
                && !compressible("image/webp")
                && !compressible("application/octet-stream")
        );
        let body = r#"{"messages":[{"content":"同席同席同席同席"}]}"#
            .repeat(200)
            .into_bytes();
        let packed = gzip(&body, Compression::fast()).unwrap();
        assert!(packed.len() < body.len() / 4);
        let mut back = Vec::new();
        flate2::read::GzDecoder::new(&packed[..])
            .read_to_end(&mut back)
            .unwrap();
        assert_eq!(back, body);
    }

    #[test]
    fn tailscale_address_must_be_in_cgnat_range() {
        assert_eq!(
            parse_tailscale_ip("100.98.117.121\n").unwrap(),
            Ipv4Addr::new(100, 98, 117, 121)
        );
        assert_eq!(
            parse_tailscale_ip("\n100.64.0.1\n100.64.0.2").unwrap(),
            Ipv4Addr::new(100, 64, 0, 1)
        );
        assert_eq!(
            parse_tailscale_ip("100.127.255.254").unwrap(),
            Ipv4Addr::new(100, 127, 255, 254)
        );
        for bad in [
            "",
            "0.0.0.0",
            "127.0.0.1",
            "192.168.1.5",
            "100.63.0.1",
            "100.128.0.1",
            "fd7a::1",
            "garbage",
        ] {
            assert!(parse_tailscale_ip(bad).is_err(), "{bad} 应被拒绝");
        }
    }

    /// 自动：第一次跳过被占的端口，选中后固定不变；手动：只用填的那个。
    #[test]
    fn auto_port_is_picked_once_and_then_stays() {
        let dir = temp_dir("ports");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();
        let ip = Ipv4Addr::LOCALHOST;
        let port_of = |listeners: &[TcpListener]| listeners[0].local_addr().unwrap().port();

        let taken = bind_first(ip, PORT..PORT + AUTO_PORTS).unwrap();
        let taken_port = taken.local_addr().unwrap().port();
        let picked = open_listeners(&core.store, ip).unwrap();
        let port = port_of(&picked);
        assert!(port > taken_port);
        assert_eq!(meta_port(&core.store, AUTO_PORT_KEY), Some(port));
        drop((picked, taken));
        assert_eq!(port_of(&open_listeners(&core.store, ip).unwrap()), port, "前面的端口空出来也不换");

        let blocker = TcpListener::bind((ip, port)).unwrap();
        assert!(open_listeners(&core.store, ip).unwrap_err().contains(&port.to_string()));
        assert_eq!(meta_port(&core.store, AUTO_PORT_KEY), Some(port), "被占也不换");
        meta_set(&core.store, PORT_KEY, &taken_port.to_string()).unwrap();
        assert_eq!(port_of(&open_listeners(&core.store, ip).unwrap()), taken_port);
        drop(blocker);

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tokens_are_64_hex_and_unique() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn sse_frames_split_lines_and_read_token_from_query() {
        assert_eq!(
            sse_frame("brain-state", "\"room\""),
            "event: brain-state\ndata: \"room\"\n\n"
        );
        assert_eq!(sse_frame("x", "a\r\nb"), "event: x\ndata: a\ndata: b\n\n");
        assert_eq!(query_token("/events?token=abc"), Some("abc"));
        assert_eq!(query_token("/events?a=1&token=abc"), Some("abc"));
        assert_eq!(query_token("/events"), None);
        assert!(token_eq("abc", "abc") && !token_eq("abd", "abc") && !token_eq("ab", "abc"));
    }

    #[test]
    fn events_broadcast_and_close_all_cut_clients() {
        let events = Events::default();
        let (_, rx, alive) = events.subscribe().unwrap();
        events.broadcast("hello");
        assert_eq!(&*rx.recv().unwrap(), "hello");
        events.close_all();
        assert!(!alive.load(Ordering::SeqCst));
        assert!(events.clients.lock().unwrap().is_empty());
        let _held: Vec<_> = (0..MAX_EVENT_CLIENTS)
            .map(|_| events.subscribe().unwrap())
            .collect();
        assert!(events.subscribe().is_none());
    }

    /// 真起一个 tiny_http，确认 SSE 帧不经缓冲、立刻到客户端，且 close_all 之后连接收线。
    #[test]
    fn sse_stream_flushes_immediately_and_closes() {
        use std::io::BufRead;
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let events = Arc::new(Events::default());
        let served = events.clone();
        let worker = std::thread::spawn(move || serve_events(&served, server.recv().unwrap()));
        let mut client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .write_all(b"GET /events HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut reader = std::io::BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("HTTP/1.1 200"), "{line}");
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
        }
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, ": connected\n");
        events.broadcast(&sse_frame("dsh-state", "{\"revision\":1}"));
        line.clear();
        reader.read_line(&mut line).unwrap();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("event: dsh-state\n"), "{line}");
        events.close_all();
        events.broadcast("ignored");
        worker.join().unwrap();
    }

    /// close_all 后对端必须真的收到 FIN（read 返回 0 或出错），不能只是服务端线程退出。
    #[test]
    fn close_all_makes_client_see_eof() {
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let events = Arc::new(Events::default());
        let served = events.clone();
        let _worker = std::thread::spawn(move || serve_events(&served, server.recv().unwrap()));
        let front = TcpListener::bind("127.0.0.1:0").unwrap();
        let front_port = front.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let front_thread = serve_front(
            front,
            SocketAddr::from(([127, 0, 0, 1], port)),
            stop.clone(),
            events.clone(),
        );
        let mut client = std::net::TcpStream::connect(("127.0.0.1", front_port)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .write_all(b"GET /events HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 256];
        while !String::from_utf8_lossy(&seen).contains(": connected\n") {
            let n = client.read(&mut buf).unwrap();
            assert!(n > 0, "握手前连接就断了");
            seen.extend_from_slice(&buf[..n]);
        }
        events.close_all();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let eof = loop {
            match client.read(&mut buf) {
                Ok(0) => break true,
                Ok(_) => continue,
                Err(e) => {
                    break !matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    )
                }
            }
        };
        assert!(eof, "close_all 之后 2 秒内客户端没收到 EOF");
        stop.store(true, Ordering::SeqCst);
        front_thread.join().unwrap();
    }

    /// 客户端发完请求就半关写端，转发层不能把还没回完的响应一起切掉。
    #[test]
    fn half_closed_client_still_gets_response() {
        let backend = TcpListener::bind("127.0.0.1:0").unwrap();
        let backend_addr = backend.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut conn, _) = backend.accept().unwrap();
            let mut request = Vec::new();
            conn.read_to_end(&mut request).unwrap(); // 读到客户端的 EOF 才会返回
            std::thread::sleep(Duration::from_millis(200));
            conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        });
        let front = TcpListener::bind("127.0.0.1:0").unwrap();
        let front_addr = front.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let front_thread = serve_front(
            front,
            backend_addr,
            stop.clone(),
            Arc::new(Events::default()),
        );
        let mut client = TcpStream::connect(front_addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .write_all(b"GET /nope HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 200 OK") && response.ends_with("ok"),
            "{response}"
        );
        stop.store(true, Ordering::SeqCst);
        front_thread.join().unwrap();
    }

    struct TestAssets;
    impl AssetProvider for TestAssets {
        fn get(&self, path: &str) -> Option<Asset> {
            match path {
                "/" | "/index.html" => Some(Asset {
                    mime_type: "text/html",
                    bytes: Cow::Borrowed(b"<!doctype html><title>tongxi</title>"),
                }),
                "/assets/app-123.js" => Some(Asset {
                    mime_type: "text/javascript",
                    bytes: Cow::Borrowed(b"console.log('ok')"),
                }),
                _ => None,
            }
        }
    }

    fn http_roundtrip(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (name, value) in headers {
            req.push_str(&format!("{name}: {value}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        stream.write_all(req.as_bytes()).unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (head, payload) = raw.split_once("\r\n\r\n").unwrap();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        (status, head.to_string(), payload.to_string())
    }

    /// 端到端走通：Gateway + Core::boot + NoopShell + EventBus SSE + AssetProvider + Weak<Core> 503 + token 重置。
    #[test]
    fn gateway_rpc_sse_and_assets_end_to_end_via_core_and_event_bus() {
        use std::io::BufRead;

        let dir = temp_dir("e2e");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();
        let gateway = init(&core, Arc::new(TestAssets)).unwrap();
        let token = gateway.0.token.lock().unwrap().clone();

        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let addr = server.server_addr().to_ip().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let stop = stop.clone();
            let server = server.clone();
            let gw = gateway.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    if let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(50)) {
                        let gw = gw.clone();
                        std::thread::spawn(move || {
                            handle(&gw.0.core, &*gw.0.assets, &gw.0.token, &gw.0.events, req)
                        });
                    }
                }
            })
        };

        // 1) AssetProvider 静态资源 & 路径穿越
        let (status, head, body) = http_roundtrip(addr, "GET", "/", &[], "");
        assert_eq!(status, 200);
        assert!(head.contains("Cache-Control: no-cache"), "{head}");
        assert!(body.contains("tongxi"), "{body}");

        let (status, head, _) = http_roundtrip(addr, "GET", "/assets/app-123.js", &[], "");
        assert_eq!(status, 200);
        assert!(head.contains("immutable"), "{head}");

        let (status, _, _) = http_roundtrip(addr, "GET", "/../secret", &[], "");
        assert_eq!(status, 400);

        // 2) /rpc 鉴权、403 DesktopOnly/未知命令、400 错参、200 正常命令
        let (status, _, _) = http_roundtrip(addr, "POST", "/rpc/app_info", &[], "{}");
        assert_eq!(status, 401);

        let auth = format!("Bearer {token}");
        let (status, _, body) =
            http_roundtrip(addr, "POST", "/rpc/app_info", &[("Authorization", &auth)], "");
        assert_eq!(status, 200, "{body}");
        let info: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(info["milestone"], 7);

        let (status, _, body) = http_roundtrip(
            addr,
            "POST",
            "/rpc/set_hud_enabled",
            &[("Authorization", &auth)],
            r#"{"enabled":true}"#,
        );
        assert_eq!(status, 403);
        assert_eq!(body, "该命令不允许远程调用");

        let (status, _, body) = http_roundtrip(
            addr,
            "POST",
            "/rpc/no_such_cmd",
            &[("Authorization", &auth)],
            "{}",
        );
        assert_eq!(status, 403);
        assert_eq!(body, "该命令不允许远程调用");

        let (status, _, _) = http_roundtrip(
            addr,
            "POST",
            "/rpc/list_conversations",
            &[("Authorization", &auth)],
            "{bad json",
        );
        assert_eq!(status, 400);

        // 3) SSE 订阅 EventBus，过滤 hud:active、转发 brain-state，reset_token 吊销旧连接
        let mut sse = TcpStream::connect(addr).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        sse.write_all(
            format!("GET /events?token={token} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes(),
        )
        .unwrap();
        let mut reader = std::io::BufReader::new(sse);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("HTTP/1.1 200"), "{line}");
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
        }
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, ": connected\n");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "\n");

        core.events.emit("hud:active", &true);
        core.events.emit("brain-state", "room-42");

        let mut got = String::new();
        for _ in 0..4 {
            line.clear();
            reader.read_line(&mut line).unwrap();
            got.push_str(&line);
            if line == "\n" {
                break;
            }
        }
        assert!(got.contains("event: brain-state\n"), "{got}");
        assert!(got.contains("data: \"room-42\"\n"), "{got}");
        assert!(!got.contains("hud:active"), "{got}");

        let reset = gateway.reset_token().unwrap();
        assert!(!reset.enabled);
        let new_tok = gateway.0.token.lock().unwrap().clone();
        assert_ne!(new_tok, token);
        let (status, _, _) = http_roundtrip(
            addr,
            "POST",
            "/rpc/app_info",
            &[("Authorization", &format!("Bearer {new_tok}"))],
            "",
        );
        assert_eq!(status, 200);

        // 4) 验证 Core 释放后 Weak<Core> 不会成环，并稳定返回 503
        core.shutdown();
        core.courier.join_threads();
        drop(core);
        assert!(gateway.0.core.upgrade().is_none(), "Gateway 不得持有强引用造成 Core 泄漏");

        let (status, _, _) = http_roundtrip(
            addr,
            "POST",
            "/rpc/app_info",
            &[("Authorization", &format!("Bearer {new_tok}"))],
            "{}",
        );
        assert_eq!(status, 503);

        stop.store(true, Ordering::SeqCst);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_assets_returns_none() {
        assert!(EmptyAssets::new().get("/").is_none());
    }
}
