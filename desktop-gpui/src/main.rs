//! 同席新桌面前端（GPUI）。照 src/ 的 TS 源码一比一移植：状态和流程照 main.ts，页面照各自的 ts 文件，样式照三份 CSS。
//! 数据只走 transport（invoke / listen）：默认进程内直连 `tongxi_core::core::Core`，也兼容 `--gateway` 网关或 `--db` 只读副本。
//!
//! 用法：tongxi-gpui.exe [--in-process --data-dir 目录] [--gateway http://地址:端口 --token-db 那份库的 hub.db | --token 令牌] [--db 副本路径]
//!                       [--veil 0-100] [--open 会话id] [--scroll-to 条号] [--autoscroll] [--switch-test]
#![windows_subsystem = "windows"]

#[allow(dead_code)] mod motion;
mod attachments;
mod backdrop;
mod brain_jobs;
mod chat;
mod data;
mod dialogs;
mod gpui_shell;
mod hud;
mod inquiries;
mod md;
mod member_panel;
mod native_sessions;
mod pages;
mod plan_graph;
mod prefs;
mod room;
mod services_page;
mod sidebar;
mod snapshot;
mod team;
mod text;
mod theme_picker;
mod transport;
mod tray;
mod types;
mod ui;

use std::{
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui_shell::GpuiShell;
use tongxi_core::{cli_open, commands, core::Core, events, project_tools, remote_gateway, web_assets};

use backdrop::{Mode, Veil};
use gpui_kit::component::{input::{InputEvent, InputState, TextareaState}, message_scroller::MessageScrollerState, Theme};
use gpui_kit::{prelude::FluentBuilder as _, *};
use image::RgbaImage;
use serde_json::json;
use transport::invoke;
use types::*;
use ui::{Face, INK, SANS};

const DEFAULT_DB: &str = r"D:\AI\tongxi\_tmp\gpui\hub-copy.db";
const LOG: &str = r"D:\AI\tongxi\_tmp\gpui\sample.log";
const BUILTIN_THEMES: &str = r"D:\AI\tongxi\src\assets\themes";
const BRAND: &str = include_str!("../../src/assets/brand.svg");
const BACKDROP_DEBOUNCE_MS: u64 = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackdropAction {
    Hit,
    ComposeSync,
    UseStaleAndSchedule { schedule: bool },
}

fn decide_backdrop_action<K: PartialEq>(
    cached_key: Option<K>,
    pending_key: Option<K>,
    current_key: K,
) -> BackdropAction {
    match cached_key {
        Some(k) if k == current_key => BackdropAction::Hit,
        Some(_) => BackdropAction::UseStaleAndSchedule {
            schedule: pending_key.as_ref() != Some(&current_key),
        },
        None => BackdropAction::ComposeSync,
    }
}
/// 七个成员运行时（main.ts 的 harnesses）和它们的 key（harnessKey）。
pub const HARNESSES: [(&str, &str); 7] = [
    ("codex-win", "codex"), ("hermes-win", "hermes"), ("dsh-win", "dsh"), ("claude-win", "claude"),
    ("opencode-win", "opencode"), ("antigravity-win", "antigravity"), ("albion-wsl", "albion"),
];
pub fn harness_key(agent: &str) -> &'static str {
    let base = snapshot::base_agent(agent);
    HARNESSES.iter().find(|h| h.0 == base).map(|h| h.1).unwrap_or("codex")
}

pub fn log(line: String) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(LOG) { let _ = writeln!(f, "{line}"); }
}
fn epoch_ms() -> u128 { SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() }

struct Args {
    in_process: bool,
    data_dir: Option<PathBuf>,
    explicit_db: bool,
    gateway: Option<String>,
    token: Option<String>,
    token_db: Option<String>,
    db: String,
    veil: Option<f32>,
    open: Option<String>,
    scroll_to: Option<usize>,
    autoscroll: bool,
    switch_test: bool,
}

fn parse_args<I, S>(iter: I) -> Args
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut a = Args {
        in_process: false,
        data_dir: None,
        explicit_db: false,
        gateway: None,
        token: None,
        token_db: None,
        db: DEFAULT_DB.into(),
        veil: None,
        open: None,
        scroll_to: None,
        autoscroll: false,
        switch_test: false,
    };
    let mut it = iter.into_iter().map(Into::into);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--in-process" => a.in_process = true,
            "--data-dir" => a.data_dir = it.next().map(PathBuf::from),
            "--gateway" => a.gateway = it.next(),
            "--token" => a.token = it.next(),
            "--token-db" => a.token_db = it.next(),
            "--db" => {
                a.db = it.next().expect("--db 路径");
                a.explicit_db = true;
            }
            "--veil" => a.veil = it.next().and_then(|v| v.parse().ok()),
            "--open" => a.open = it.next(),
            "--scroll-to" => a.scroll_to = it.next().and_then(|v| v.parse().ok()),
            "--autoscroll" => a.autoscroll = true,
            "--switch-test" => a.switch_test = true,
            _ => {}
        }
    }
    a
}

fn args() -> Args {
    parse_args(std::env::args().skip(1))
}

#[derive(Clone)]
struct InProcessHost {
    core: Arc<Core>,
    shell: Arc<GpuiShell>,
}
impl Global for InProcessHost {}

/// 选非进程内后端：给了网关就用网关（连得上为准），否则只读副本。
fn remote_or_snapshot_backend(args: &Args) -> Arc<dyn transport::Backend> {
    if let Some(url) = &args.gateway {
        let token = args.token.clone().or_else(|| {
            let db = rusqlite::Connection::open_with_flags(args.token_db.as_ref()?, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
            db.query_row("SELECT value FROM metadata WHERE key='remote_gateway_token'", [], |r| r.get(0)).ok()
        });
        if let Some(token) = token {
            let gateway = transport::Gateway::new(url, token);
            match transport::Backend::call(&gateway, "app_info", &json!({})) {
                Ok(_) => return Arc::new(gateway),
                Err(e) => log(format!("网关 {url} 连不上（{e}），改用只读副本")),
            }
        }
    }
    Arc::new(snapshot::Snapshot::open(&args.db).expect("打不开库副本"))
}

/// 同席启动时：还开着的 CLI 窗口继续盯着；已经关掉的立刻收回（补上 CLI 里的对话）。
fn restore_cli_handoffs(core: &Arc<Core>) {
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

fn embedded_or_empty_assets() -> Arc<dyn web_assets::AssetProvider> {
    #[cfg(feature = "embedded-assets")]
    {
        web_assets::EmbeddedAssets::new()
    }
    #[cfg(not(feature = "embedded-assets"))]
    {
        web_assets::EmptyAssets::new()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Filter { All, Direct, Group }
#[derive(Clone, Copy, PartialEq)]
pub enum Screen { Chat, Services }

/// 打开着的项目成员会话（main.ts 的 projectAgentChatDetails + projectTranscript）。
pub struct Room { pub group: String, pub agent: String, pub chat: String, pub detail: ConversationDetail, pub entries: Rc<Vec<data::Entry>>, pub sending: bool }

struct Auto { up: bool, ix: usize, last: Option<Instant>, frames: Vec<f32> }

/// 附件缩略图：后台线程解码、缩到 68×68（显示 34px 的两倍）再缓存。直接 img(路径) 会把原图按原尺寸解码并一直留着，
/// 3906 条那个会话有 157 张截图，滚一遍多占约 300 MB；缩好后一共约 3 MB。None = 正在解码。
pub struct Thumbs(HashMap<std::path::PathBuf, Option<Arc<RenderImage>>>);

pub fn thumb(thumbs: &Entity<Thumbs>, path: &std::path::Path, cx: &mut App) -> Option<Arc<RenderImage>> {
    if let Some(done) = thumbs.read(cx).0.get(path) { return done.clone(); }
    thumbs.update(cx, |t, _| { t.0.insert(path.to_path_buf(), None); });
    let (thumbs, path) = (thumbs.clone(), path.to_path_buf());
    cx.spawn(async move |cx| {
        let file = path.clone();
        let image = cx.background_executor().spawn(async move { image::open(&file).ok().map(|i| ui::render_image(i.thumbnail(68, 68).to_rgba8())) }).await;
        // 解码失败（文件没了）就一直留空，不反复重试。
        if let Some(image) = image { let _ = thumbs.update(cx, |t, cx| { t.0.insert(path, Some(image)); cx.notify(); }); }
    }).detach();
    None
}

/// 根视图：字段照 main.ts 顶部的那些全局变量（agents、conversations、detail、selectedId、activeProjectModule…）。
pub struct Hub {
    // ---- 后端来的数据 ----
    pub agents: Vec<Agent>,
    pub info: AppInfo,
    pub leader: String,
    pub conversations: Vec<Conversation>,
    pub own: OwnAvatars,
    pub rooms_by_group: HashMap<String, Vec<ProjectAgentChat>>,
    pub projects: HashMap<String, String>,
    pub open_inquiries: HashMap<String, usize>,
    pub live_brain_jobs: HashMap<String, usize>,
    pub inquiries: inquiries::InquiriesState,
    pub brain_jobs: brain_jobs::BrainJobsState,
    pub services: services_page::ServicesState,
    pub theme_picker: theme_picker::ThemePickerState,
    pub dialogs: dialogs::DialogsState,
    pub member_panel: member_panel::MemberPanelState,
    pub native_sessions: native_sessions::NativeSessionsState,
    pub archived_filter: bool,
    pub renaming_conv: Option<(String, Entity<InputState>, String, Subscription)>,
    pub runtimes: HashMap<String, RuntimeSnapshot>,
    pub detail: Option<ConversationDetail>,
    pub room: Option<Room>,
    /// 团队对话页、私聊 / 群聊页的状态（只留当前页那份）。
    pub team: Option<team::Team>,
    pub chat: Option<chat::Chat>,
    /// 最近一次讨论（discussion-state）：群聊页判断「另一个群聊正在讨论」用。
    pub discussions_latest: Option<Discussion>,
    // ---- 导航 ----
    pub screen: Screen,
    pub selected: Option<String>,
    pub module: Option<String>,
    pub expanded: Option<String>,
    pub filter: Filter,
    pub booted: bool,
    pub boot_error: Option<String>,
    pub toast: Option<(SharedString, bool, u64)>,
    pub shared: std::collections::HashSet<String>,
    /// 点过一次停止、正在写交接的主脑会话。
    pub wrapping: std::collections::HashSet<String>,
    /// 按会话暂存的待发送附件与正在进行的附件保存计数。
    pub pending_attachments: HashMap<String, Vec<attachments::StagedAttachment>>,
    pub staging_attachments: HashMap<String, usize>,
    pub hud_active: bool,
    pub main_window: AnyWindowHandle,
    // ---- 界面 ----
    pub thumbs: Entity<Thumbs>,
    pub scroller: Entity<MessageScrollerState>,
    pub input: Entity<TextareaState>,
    pub search: Entity<InputState>,
    pub sidebar_scroll: ScrollHandle,
    pub sidebar_scrolled: bool,
    pub faces: HashMap<String, Rc<Face>>,
    pub btn: Hsla,
    pub btn_soft: Hsla,
    pub brand: ImageSource,
    pub theme_id: String,
    pub theme_veil: f32,
    picture: Option<RgbaImage>,
    mode: Mode,
    veil: Veil,
    backdrop: Option<((Size<Pixels>, f32), Arc<RenderImage>)>,
    backdrop_seq: u64,
    backdrop_pending: Option<(Size<Pixels>, f32)>,
    // ---- 测量 ----
    started: Instant,
    first_frame: bool,
    pub switching: Option<Instant>,
    open_arg: Option<String>,
    scroll_to: Option<usize>,
    autoscroll: bool,
    switch_test: bool,
    auto: Option<Auto>,
    _subscriptions: Vec<Subscription>,
}

impl Hub {
    fn new(args: &Args, started: Instant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let input = cx.new(|cx| TextareaState::new(window, cx).submit_on_enter(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索会话或消息"));
        let thumbs = cx.new(|_| Thumbs(Default::default()));
        let subscriptions = vec![
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                // Enter 发送、Shift+Enter 换行（project-agent-chat-composer 的 keydown）。
                InputEvent::PressEnter { shift: false, .. } => this.submit_input(window, cx),
                InputEvent::Change => this.sync_draft(cx),
                _ => {}
            }),
            cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| if matches!(event, InputEvent::Change) { cx.notify(); }),
        ];
        let mut hub = Self {
            agents: Vec::new(), info: AppInfo::default(), leader: "Leader".into(), conversations: Vec::new(), own: OwnAvatars::default(),
            rooms_by_group: HashMap::new(), projects: HashMap::new(), open_inquiries: HashMap::new(), live_brain_jobs: HashMap::new(),
            inquiries: Default::default(), brain_jobs: Default::default(), services: Default::default(), theme_picker: Default::default(),
            dialogs: Default::default(), member_panel: Default::default(), native_sessions: Default::default(),
            archived_filter: false, renaming_conv: None,
            runtimes: HashMap::new(), detail: None, room: None,
            team: None, chat: None, discussions_latest: None,
            screen: Screen::Chat, selected: prefs::get("hub.selected"), module: None, expanded: None, filter: Filter::All, booted: false, boot_error: None,
            toast: None, shared: Default::default(), wrapping: Default::default(),
            pending_attachments: HashMap::new(), staging_attachments: HashMap::new(),
            hud_active: false, main_window: gpui_kit::Window::window_handle(window),
            thumbs, scroller, input, search, sidebar_scroll: ScrollHandle::new(), sidebar_scrolled: false, faces: HashMap::new(),
            btn: hsla(248. / 360., 0.34, 0.64, 1.), btn_soft: hsla(0., 0., 1., 0.64), brand: ui::svg_image(BRAND).expect("brand.svg"),
            theme_id: "chenwu".into(), theme_veil: 50., picture: None, mode: Mode::Cover, veil: backdrop::veil_at(50.), backdrop: None, backdrop_seq: 0, backdrop_pending: None,
            started, first_frame: false, switching: None, open_arg: args.open.clone(), scroll_to: args.scroll_to, autoscroll: args.autoscroll, switch_test: args.switch_test,
            auto: None, _subscriptions: subscriptions,
        };
        hub.listen_events(cx);
        hub.load_theme(args.veil, cx);
        hub.boot(window, cx);
        hub
    }

    pub fn toast(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let seq = self.toast.as_ref().map_or(1, |t| t.2 + 1);
        self.toast = Some((text.into(), error, seq));
        cx.notify();
        // 4.2 秒后收起（main.ts 的 toast）。
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(4200)).await;
            let _ = this.update(cx, |this, cx| if this.toast.as_ref().is_some_and(|t| t.2 == seq) { this.toast = None; cx.notify(); });
        }).detach();
    }

    // ---------- 成员名（main.ts 的 member / globalMember） ----------

    /// 成员本身：额外席位叫「Claude 2号」，主脑席位叫 Leader。
    pub fn global_name(&self, id: &str) -> String {
        let base = snapshot::base_agent(id);
        let owner = self.agents.iter().find(|a| a.id == base).map(|a| a.name.clone()).unwrap_or_else(|| id.to_string());
        if id.ends_with("-brain") { self.leader.clone() } else if base != id { format!("{owner} {}号", id.rsplit('-').next().unwrap_or("")) } else { owner }
    }
    /// 在项目里优先用这个项目给它起的名字（后端算好的 name）。
    pub fn member_name(&self, id: &str) -> String {
        match id {
            "user" => "你".into(),
            "hub" => "同席".into(),
            _ => self.detail.as_ref().and_then(|d| d.project_agent_chats.iter().find(|c| c.agent_id == id)).map(|c| c.name.clone()).filter(|n| !n.is_empty())
                .unwrap_or_else(|| self.global_name(id)),
        }
    }

    /// 成员头像（缓存解码结果；main.ts 的 avatar）。
    pub fn agent_face(&mut self, id: &str) -> Rc<Face> {
        let base = snapshot::base_agent(id).to_string();
        if let Some(f) = self.faces.get(&base) { return f.clone(); }
        let agent = self.agents.iter().find(|a| a.id == base);
        let f = Rc::new(ui::face_of(agent.and_then(|a| a.avatar.as_deref()), &self.global_name(&base)));
        self.faces.insert(base, f.clone());
        f
    }
    pub fn conversation_face(&mut self, id: &str) -> Option<Rc<Face>> {
        let key = format!("conversation:{id}");
        if let Some(f) = self.faces.get(&key) { return Some(f.clone()); }
        let f = Rc::new(ui::face_of(Some(self.own.conversations.get(id)?), ""));
        self.faces.insert(key, f.clone());
        Some(f)
    }
    /// 你自己的头像（own_avatars 里的 user；没有就画「你」）。
    pub fn own_face(&mut self) -> Rc<Face> {
        if let Some(f) = self.faces.get("own") { return f.clone(); }
        let f = Rc::new(ui::face_of(self.own.user.as_deref(), "你"));
        self.faces.insert("own".into(), f.clone());
        f
    }

    // ---------- 启动（main.ts 的 boot） ----------

    fn boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let statuses: Vec<_> = HARNESSES.iter().map(|(_, key)| invoke::<RuntimeSnapshot>(cx, format!("{key}_status"), json!({}))).collect();
        let (agents, info, own, leader) = (
            invoke::<Vec<Agent>>(cx, "list_agents", json!({})), invoke::<AppInfo>(cx, "app_info", json!({})),
            invoke::<OwnAvatars>(cx, "own_avatars", json!({})), invoke::<String>(cx, "leader_name", json!({})),
        );
        cx.spawn_in(window, async move |this, cx| {
            let t = Instant::now();
            let result: transport::Result<()> = async {
                let mut snaps = Vec::new();
                for s in statuses { snaps.push(s.await?); }
                let (agents, info, own, leader) = (agents.await?, info.await?, own.await?, leader.await?);
                this.update(cx, |this, cx| {
                    for ((agent, _), snap) in HARNESSES.iter().zip(snaps) { this.runtimes.insert(agent.to_string(), snap); }
                    (this.agents, this.info, this.own, this.leader) = (agents, info, own, leader);
                    cx.notify();
                }).ok();
                Ok(())
            }.await;
            log(format!("boot 基础数据 {:.1}ms", t.elapsed().as_secs_f32() * 1000.0));
            match result {
                Err(e) => { let _ = this.update(cx, |this, cx| { this.boot_error = Some(e); cx.notify(); }); }
                Ok(()) => { let _ = this.update_in(cx, |this, window, cx| this.refresh_list(true, window, cx)); }
            }
        }).detach();
    }

    /// 重新取会话列表；项目群顺带取它的成员会话和协作问答数（侧栏要画子栏、「N 问」角标）。
    pub fn refresh_list(&mut self, initial: bool, window: &mut Window, cx: &mut Context<Self>) {
        let list = invoke::<Vec<Conversation>>(cx, "list_conversations", json!({ "search": "", "archived": self.archived_filter }));
        cx.spawn_in(window, async move |this, cx| {
            let conversations = match list.await { Ok(c) => c, Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); return; } };
            let groups: Vec<String> = conversations.iter().filter(|c| c.kind == "group").map(|c| c.id.clone()).collect();
            let Ok(tasks) = this.update(cx, |_, cx| groups.iter().map(|id| (id.clone(),
                invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": id })),
                invoke::<Vec<Inquiry>>(cx, "project_inquiries", json!({ "conversationId": id })),
                invoke::<i64>(cx, "brain_live_jobs", json!({ "conversationId": id })))).collect::<Vec<_>>()) else { return };
            let mut rooms = HashMap::new();
            let mut projects = HashMap::new();
            let mut inquiries = HashMap::new();
            let mut live_jobs = HashMap::new();
            for (id, detail, asks, live) in tasks {
                if let Ok(d) = detail.await { if let Some(p) = &d.project { projects.insert(id.clone(), p.name.clone()); } rooms.insert(id.clone(), d.project_agent_chats); }
                if let Ok(a) = asks.await { inquiries.insert(id.clone(), a.iter().filter(|q| q.status == "open").count()); }
                if let Ok(n) = live.await { live_jobs.insert(id, n.max(0) as usize); }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                (this.conversations, this.rooms_by_group, this.projects, this.open_inquiries, this.live_brain_jobs) = (conversations, rooms, projects, inquiries, live_jobs);
                if initial {
                    this.booted = true;
                    // 测量：--open 指定的成员会话；否则上次选的会话，再否则第一个群（boot 的 initial）。
                    let wanted = this.open_arg.clone().and_then(|chat| this.rooms_by_group.iter().find_map(|(g, rs)| rs.iter().find(|r| r.conversation_id == chat).map(|r| (g.clone(), r.agent_id.clone()))));
                    match wanted {
                        Some((group, agent)) => { prefs::set(&format!("hub.project-module.{group}"), &agent); this.select_conversation(group, window, cx); }
                        None => {
                            let initial = this.selected.clone().filter(|id| this.conversations.iter().any(|c| &c.id == id))
                                .or_else(|| this.conversations.iter().find(|c| c.kind == "group").or(this.conversations.first()).map(|c| c.id.clone()));
                            if let Some(id) = initial { this.select_conversation(id, window, cx); }
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    /// main.ts 的 selectConversation：取详情；项目群按记住的模块（默认团队对话）打开。
    pub fn select_conversation(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.member_panel.open && self.member_panel.conversation_id != id {
            self.close_member_panel(cx);
        }
        self.switching = Some(Instant::now());
        self.screen = Screen::Chat;
        self.selected = Some(id.clone());
        prefs::set("hub.selected", &id);
        let task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": id }));
        cx.spawn_in(window, async move |this, cx| {
            let detail = task.await;
            let _ = this.update_in(cx, |this, window, cx| match detail {
                Err(e) => this.toast(e, true, cx),
                Ok(detail) if this.selected.as_deref() == Some(&detail.conversation.id) => {
                    let group = detail.conversation.id.clone();
                    let project = detail.project.is_some();
                    if project {
                        this.rooms_by_group.insert(group.clone(), detail.project_agent_chats.clone());
                        let saved = prefs::get(&format!("hub.project-module.{group}")).unwrap_or_else(|| "team".into());
                        let valid = matches!(saved.as_str(), "team" | "inquiries" | "brain-jobs") || detail.project_agent_chats.iter().any(|c| c.agent_id == saved);
                        this.module = Some(if valid { saved } else { "team".into() });
                        this.expanded = Some(group.clone());
                    } else { this.module = None; }
                    this.detail = Some(detail);
                    this.team = None;
                    this.chat = None;
                    match this.module.clone() {
                        Some(m) if project && !matches!(m.as_str(), "team" | "inquiries" | "brain-jobs") => this.open_room(group, m, window, cx),
                        Some(m) if project && m == "inquiries" => { this.room = None; this.refresh_inquiries(group, cx); this.page_ready(); }
                        Some(m) if project && m == "brain-jobs" => { this.room = None; this.refresh_brain_jobs(group, cx); this.page_ready(); }
                        _ => { this.room = None; this.page_ready(); }
                    }
                    cx.notify();
                }
                Ok(_) => {}
            });
        }).detach();
    }

    /// main.ts 的 selectProjectModule：团队对话 / 协作问答 / Leader 任务 / 某个成员会话。
    pub fn select_module(&mut self, group: String, module: String, window: &mut Window, cx: &mut Context<Self>) {
        prefs::set(&format!("hub.project-module.{group}"), &module);
        if self.selected.as_deref() != Some(&group) || self.screen != Screen::Chat { return self.select_conversation(group, window, cx); }
        self.switching = Some(Instant::now());
        self.module = Some(module.clone());
        self.expanded = Some(group.clone());
        self.team = None;
        self.chat = None;
        if matches!(module.as_str(), "team" | "inquiries" | "brain-jobs") {
            self.room = None;
            if module == "inquiries" { self.refresh_inquiries(group, cx); }
            else if module == "brain-jobs" { self.refresh_brain_jobs(group, cx); }
            self.page_ready();
        } else { self.open_room(group, module, window, cx); }
        cx.notify();
    }

    fn page_ready(&mut self) {
        if let Some(t) = self.switching.take() { log(format!("切换（{}）读取完成 {:.1}ms", self.module.as_deref().unwrap_or("会话"), t.elapsed().as_secs_f32() * 1000.0)); self.switching = Some(t); }
    }

    // ---------- 事件（main.ts boot 里的 listen） ----------

    fn listen_events(&mut self, cx: &mut Context<Self>) {
        let hub = cx.weak_entity();
        for (agent, key) in HARNESSES {
            let hub = hub.clone();
            transport::listen(cx, &format!("{key}-state"), move |payload, cx| {
                // EventBus::notify_state 只发 null 通知（不带快照），收到后自己拉 `<key>_status`；若携带快照则兼容直接采用。
                if let Ok(snapshot) = serde_json::from_value::<RuntimeSnapshot>(payload.clone()) {
                    let _ = hub.update(cx, |this, cx| this.adopt_runtime(agent, snapshot, cx));
                    return;
                }
                if payload.is_null() {
                    let task = invoke::<RuntimeSnapshot>(cx, format!("{key}_status"), json!({}));
                    let hub = hub.clone();
                    cx.spawn(async move |cx| {
                        if let Ok(snapshot) = task.await {
                            let _ = hub.update(cx, |this, cx| this.adopt_runtime(agent, snapshot, cx));
                        }
                    })
                    .detach();
                }
            });
        }
        let h = hub.clone();
        transport::listen(cx, "brain-state", move |payload, cx| {
            let Some(group) = payload.as_str().map(str::to_string) else { return };
            let _ = h.update(cx, |this, cx| this.brain_state(group, cx));
        });
        let h = hub.clone();
        transport::listen(cx, "brain-wrap-up", move |_, cx| { let _ = h.update(cx, |this, cx| { let l = this.leader.clone(); this.toast(format!("{l}正在写交接，写完自动退出（最多两分钟）；要立即退出再关一次"), false, cx) }); });
        // 群聊讨论进度：running / cancelling 时刷新列表，结束重取会话补上正文。
        let h = hub.clone();
        transport::listen(cx, "discussion-state", move |payload, cx| {
            let Ok(event) = serde_json::from_value::<types::DiscussionEvent>(payload.clone()) else { return };
            let _ = h.update(cx, |this, cx| this.adopt_discussion(event.discussion, cx));
        });
        let h = hub.clone();
        transport::listen(cx, "hud:active", move |payload, cx| {
            let open = payload.as_bool().unwrap_or(false);
            let _ = h.update(cx, |this, cx| {
                this.hud_active = open;
                cx.notify();
            });
        });
        // 断线重连：把各成员运行状态重新取一遍（onRemoteReconnect）。
        transport::listen(cx, transport::RECONNECTED, move |_, cx| {
            let _ = hub.update(cx, |_, cx| for (agent, key) in HARNESSES {
                let task = invoke::<RuntimeSnapshot>(cx, format!("{key}_status"), json!({}));
                cx.spawn(async move |this, cx| if let Ok(s) = task.await { let _ = this.update(cx, |this, cx| this.adopt_runtime(agent, s, cx)); }).detach();
            });
        });
    }

    /// 某成员的运行状态变了：打开着的成员会话跟着流式更新；它的运行结束时重新载入会话和列表（main.ts 的 onState）。
    pub fn adopt_runtime(&mut self, agent: &str, snapshot: RuntimeSnapshot, cx: &mut Context<Self>) {
        let old = self.runtimes.insert(agent.to_string(), snapshot);
        if let Some(room) = &self.room {
            if snapshot::base_agent(&room.agent) == agent {
                let chat = room.chat.clone();
                let runtime = self.runtimes.get(agent);
                let was = data::busy_in(old.as_ref(), &chat);
                let now = data::busy_in(runtime, &chat);
                let entries = Rc::new(data::timeline(&room.agent, &room.detail, runtime));
                self.set_entries(entries, cx);
                if was && !now { self.reload_room(cx); }
            }
        }
        cx.notify();
    }

    fn brain_state(&mut self, group: String, cx: &mut Context<Self>) {
        self.schedule_inquiries_refresh(group.clone(), cx);
        self.schedule_brain_jobs_refresh(group.clone(), cx);
        let refresh_team = self.selected.as_deref() == Some(&group) && self.module.as_deref() == Some("team");
        if !refresh_team { return; }
        let detail = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": group }));
        cx.spawn(async move |this, cx| {
            if let Ok(d) = detail.await {
                let _ = this.update(cx, |this, cx| if this.selected.as_deref() == Some(&d.conversation.id) { this.detail = Some(d); cx.notify(); });
            }
        }).detach();
    }

    /// 打开主题背景弹窗（侧栏底部「主题背景」按钮及外部入口复用）。
    pub fn open_theme_modal(&mut self, cx: &mut Context<Self>) {
        self.close_context_menu(cx);
        self.theme_picker.modal_open = true;
        if !self.theme_picker.loaded {
            self.load_custom_backgrounds(cx);
        }
        cx.notify();
    }

    // ---------- 主题背景（theme_picker.ts） ----------

    fn load_theme(&mut self, veil: Option<f32>, cx: &mut Context<Self>) {
        let mut saved = theme_picker::load_saved_choice();
        if let Some(v) = veil { saved.veil = v.clamp(0.0, 100.0); }
        self.theme_id = saved.id.clone();
        self.theme_veil = saved.veil;
        self.veil = backdrop::veil_at(saved.veil);
        if saved.id == "plain" { return; }
        let custom = saved.id.strip_prefix("custom:").map(str::to_string);
        let (image, list) = match &custom {
            Some(c) => (Some(invoke::<String>(cx, "background_image", json!({ "id": c }))), Some(invoke::<Vec<types::Background>>(cx, "list_backgrounds", json!({})))),
            None => (None, None),
        };
        cx.spawn(async move |this, cx| {
            let mut picture = None;
            let mut mode = Mode::Cover;
            if let (Some(image), Some(list)) = (image, list) {
                if let (Ok(url), Ok(list)) = (image.await, list.await) {
                    use base64::Engine;
                    picture = url.split_once(',').and_then(|(_, b)| base64::engine::general_purpose::STANDARD.decode(b).ok()).and_then(|b| image::load_from_memory(&b).ok()).map(|i| i.to_rgba8());
                    // shortcut: 彩底立绘（四边不白）同席是普通叠放不正片叠底、暗图会加厚面板，这里都没做；换到这类图再补。
                    if list.iter().any(|b| Some(&b.id) == custom.as_ref() && b.mode == "figure") { mode = Mode::Figure; }
                }
            }
            if picture.is_none() {
                let builtin = if custom.is_some() { "chenwu".to_string() } else { saved.id };
                picture = image::open(format!(r"{BUILTIN_THEMES}\{builtin}.webp")).ok().map(|i| i.to_rgba8())
                    .or_else(|| theme_picker::builtin_picture(&builtin));
            }
            let _ = this.update(cx, |this, cx| {
                // 按钮色 hsl(h 34% 64%)，取自背景图（accent.ts）；你的消息底 = color-mix(按钮色 20%, 白 .55)。
                let h = picture.as_ref().map(backdrop::hue).unwrap_or(248.0) / 360.0;
                this.btn = hsla(h, 0.34, 0.64, 1.0);
                let b = Rgba::from(this.btn);
                let mix = |c: f32| (c * 0.2 + 0.55 * 0.8) / 0.64;
                this.btn_soft = Rgba { r: mix(b.r), g: mix(b.g), b: mix(b.b), a: 0.64 }.into();
                (this.picture, this.mode, this.backdrop) = (picture, mode, None);
                cx.notify();
            });
        }).detach();
    }

    /// 侧栏和主区贴满窗口，背景连同两块的磨砂一起合成一张图；窗口尺寸或缩放变了后走 80ms 去抖异步合成，期间直接复用旧图拉伸显示（0ms 阻塞）。
    fn ensure_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Arc<RenderImage> {
        let key = (window.viewport_size(), window.scale_factor());
        let cached_key = self.backdrop.as_ref().map(|(k, _)| *k);
        match decide_backdrop_action(cached_key, self.backdrop_pending, key) {
            BackdropAction::Hit => self.backdrop.as_ref().unwrap().1.clone(),
            BackdropAction::UseStaleAndSchedule { schedule } => {
                if schedule {
                    self.schedule_backdrop_compose(key, window, cx);
                }
                self.backdrop.as_ref().unwrap().1.clone()
            }
            BackdropAction::ComposeSync => {
                self.backdrop_seq = self.backdrop_seq.wrapping_add(1);
                self.backdrop_pending = None;
                let t = Instant::now();
                let (vp, scale) = key;
                let (w, h) = (f32::from(vp.width), f32::from(vp.height));
                let bgra = backdrop::compose_flat_bgra(self.picture.as_ref(), &self.mode, &self.veil, w, h, sidebar::width(w), scale);
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
                self.backdrop = Some((key, img.clone()));
                log(format!("backdrop {}x{} scale {scale} 同步合成 {:.1}ms", (w * scale) as u32, (h * scale) as u32, t.elapsed().as_secs_f32() * 1000.0));
                img
            }
        }
    }

    fn schedule_backdrop_compose(&mut self, key: (Size<Pixels>, f32), window: &mut Window, cx: &mut Context<Self>) {
        self.backdrop_seq = self.backdrop_seq.wrapping_add(1);
        self.backdrop_pending = Some(key);
        let seq = self.backdrop_seq;
        let (vp, scale) = key;
        let (w, h) = (f32::from(vp.width), f32::from(vp.height));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(BACKDROP_DEBOUNCE_MS)).await;
            let Ok(Some((picture, mode, veil))) = this.update(cx, |this, _| {
                (this.backdrop_seq == seq && this.backdrop.is_some())
                    .then(|| (this.picture.clone(), this.mode, this.veil))
            }) else {
                return;
            };
            let t = Instant::now();
            let bgra = cx
                .background_executor()
                .spawn(async move {
                    backdrop::compose_flat_bgra(picture.as_ref(), &mode, &veil, w, h, sidebar::width(w), scale)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.backdrop_seq != seq || this.backdrop.is_none() {
                    return;
                }
                if let Some((_, old)) = this.backdrop.take() {
                    let _ = window.drop_image(old);
                }
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
                this.backdrop = Some((key, img));
                this.backdrop_pending = None;
                log(format!("backdrop {}x{} scale {scale} 异步合成 {:.1}ms", (w * scale) as u32, (h * scale) as u32, t.elapsed().as_secs_f32() * 1000.0));
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- 测量 ----------

    fn tick_autoscroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auto) = self.auto.as_mut() else { return };
        let now = Instant::now();
        if let Some(last) = auto.last { auto.frames.push((now - last).as_secs_f32() * 1000.0); }
        auto.last = Some(now);
        let n = self.room.as_ref().map_or(0, |r| r.entries.len());
        // 每帧挪一条：长消息平均几百 px，相当于很快的甩动；先到顶再回底，把每条都画一遍。
        if auto.up {
            if auto.ix == 0 { auto.up = false; log(format!("autoscroll 到顶 epoch {}", epoch_ms())); } else { auto.ix -= 1; }
        } else if auto.ix + 1 >= n {
            let mut f = std::mem::take(&mut auto.frames);
            f.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p = |q: f32| f[((f.len() as f32 * q) as usize).min(f.len() - 1)];
            let over = |ms: f32| f.iter().filter(|&&x| x > ms).count();
            log(format!("autoscroll 完 {} 帧 p50 {:.1} p95 {:.1} p99 {:.1} max {:.1}ms, >20ms {} 帧, >34ms {} 帧 epoch {}",
                f.len(), p(0.5), p(0.95), p(0.99), f[f.len() - 1], over(20.0), over(34.0), epoch_ms()));
            self.auto = None;
            self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
            return;
        } else { auto.ix += 1; }
        let ix = auto.ix;
        self.scroller.update(cx, |s, cx| { s.scroll_to_offset(ListOffset { item_ix: ix, offset_in_item: px(0.) }, cx); });
        window.request_animation_frame();
    }

    fn start_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (target, auto, switch_test) = (self.scroll_to, self.autoscroll, self.switch_test);
        cx.spawn_in(window, async move |this, cx| {
            // 等第一页载完再开始。
            for _ in 0..200 {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if this.update(cx, |this, _| this.room.is_some() || (this.booted && this.detail.is_some())).unwrap_or(false) { break; }
            }
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(ix) = target { this.scroller.update(cx, |s, cx| { s.scroll_to_item(ix, cx); }); }
                let n = this.room.as_ref().map_or(0, |r| r.entries.len());
                if auto && n > 0 { this.auto = Some(Auto { up: true, ix: n - 1, last: None, frames: Vec::new() }); log(format!("autoscroll 开始 {n} 条 epoch {}", epoch_ms())); }
                cx.notify();
            });
            // 切换测试：在各项目群的成员会话之间来回切，每次隔 1.5 秒（和点侧栏走同一个 select_module）。
            if switch_test {
                let order = this.update(cx, |this, _| {
                    let start = this.room.as_ref().map(|r| (r.group.clone(), r.agent.clone()));
                    let mut others: Vec<(String, String)> = this.rooms_by_group.iter().flat_map(|(g, rs)| rs.iter().map(move |r| (g.clone(), r.agent_id.clone()))).filter(|x| Some(x) != start.as_ref()).collect();
                    others.sort();
                    let mut order = Vec::new();
                    for o in others.into_iter().take(3) { order.push(o); if let Some(s) = &start { order.push(s.clone()); } }
                    order
                }).unwrap_or_default();
                for (g, m) in order {
                    cx.background_executor().timer(Duration::from_millis(1500)).await;
                    let _ = this.update_in(cx, |this, window, cx| this.select_module(g, m, window, cx));
                }
            }
        }).detach();
    }
}

impl Render for Hub {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = self.ensure_backdrop(window, cx);
        if !self.first_frame {
            self.first_frame = true;
            let started = self.started;
            log(format!("首次 render 开始 {:.1}ms（{}）", started.elapsed().as_secs_f32() * 1000.0, transport::describe(cx)));
            window.on_next_frame(move |_, _| log(format!("首帧画完（下一帧开始）{:.1}ms epoch {}", started.elapsed().as_secs_f32() * 1000.0, epoch_ms())));
            self.start_tests(window, cx);
        }
        if let Some(t) = self.switching.take().filter(|_| self.room.is_some() || self.module.as_deref().is_some_and(|m| matches!(m, "team" | "inquiries" | "brain-jobs")) || self.detail.is_some()) {
            let n = self.room.as_ref().map_or(0, |r| r.entries.len());
            window.on_next_frame(move |_, _| log(format!("切换 {n} 条：到下一帧 {:.1}ms", t.elapsed().as_secs_f32() * 1000.0)));
        }
        self.tick_autoscroll(window, cx);

        let vp = window.viewport_size();
        let side_w = sidebar::width(f32::from(vp.width));
        let window_button = |id: &'static str, glyph: &'static str| div().id(id).size(px(32.)).rounded(px(8.)).flex().items_center().justify_center().cursor_pointer()
            // □ × 用 Noto Sans SC 会是全角大方块；Chromium 实际落到了 Segoe UI 上，这里也指定它。
            .font_family("Segoe UI").text_size(px(15.)).text_color(rgb(0x666d8c)).hover(|d| d.bg(rgba(0xffffff8c))).child(glyph);
        let main = self.main_area(window, cx);
        let overlays = self.render_all_overlays(window, cx);
        let toast = self.toast.clone();
        let hud_active = self.hud_active;
        div().size_full().relative().font_family(SANS).text_size(px(14.)).text_color(rgba(INK))
            .child(img(bg).absolute().top_0().left_0().w(vp.width).h(vp.height).object_fit(ObjectFit::Fill))
            .child(div().absolute().top_0().left_0().size_full().flex().child(self.sidebar(side_w, window, cx)).child(main))
            // 窗口按钮：和会话头同一行、贴主区右上角（HUD、最小化、最大化、退出）。
            .child(div().absolute().top(px(18.)).right(px(12.)).flex().gap(px(2.))
                .child(window_button("hud", "▣")
                    .when(hud_active, |d| d.text_color(rgba(ui::ACCENT2)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_hud(cx))))
                .child(window_button("min", "−").on_click(|_, window, _| window.minimize_window()))
                .child(window_button("max", "□").on_click(|_, window, _| window.zoom_window()))
                .child(window_button("close", "×").on_click(|_, _, cx| {
                    if let Some(host) = cx.try_global::<InProcessHost>() {
                        host.core.request_quit();
                    } else {
                        cx.quit();
                    }
                })))
            .children(overlays)
            // 提示条（#toast）：底部居中的玻璃小条，错误是淡红字。
            .when_some(toast, |d, (text, error, _)| d.child(div().absolute().bottom(px(28.)).left_0().right_0().flex().justify_center()
                .child(div().max_w(px(560.)).px(px(16.)).py(px(9.)).rounded(px(12.)).bg(rgba(0xfbfbffeb)).border_1().border_color(rgba(0xffffffeb))
                    .shadow(vec![BoxShadow { color: rgba(0x464a8233).into(), offset: point(px(0.), px(10.)), blur_radius: px(30.), spread_radius: px(0.), inset: false }])
                    .text_size(px(13.)).text_color(if error { rgb(0xb0634f) } else { rgba(INK) }).child(text))))
    }
}

impl Hub {
    /// 主区按路由出页（main.ts 的 renderChat / renderServices）。
    fn main_area(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let narrow = f32::from(window.viewport_size().width) <= 980.0;
        if let Some(e) = &self.boot_error {
            return pages::message_page("本地工作空间未能打开。", e.clone()).into_any_element();
        }
        if !self.booted { return pages::message_page("", "正在打开你的工作空间…".into()).into_any_element(); }
        if self.screen == Screen::Services { return pages::services(self, narrow, window, cx).into_any_element(); }
        let Some(detail) = &self.detail else { return pages::message_page("", "正在打开…".into()).into_any_element() };
        if detail.project.is_some() {
            match self.module.as_deref() {
                Some("team") => return pages::team(self, narrow, window, cx).into_any_element(),
                Some("inquiries") => return pages::inquiries(self, narrow, window, cx).into_any_element(),
                Some("brain-jobs") => return pages::brain_jobs(self, narrow, window, cx).into_any_element(),
                Some(_) if self.room.is_some() => return self.room_page(narrow, window, cx).into_any_element(),
                _ => return pages::message_page("", "正在载入会话…".into()).into_any_element(),
            }
        }
        pages::chat(self, narrow, window, cx).into_any_element()
    }

    pub fn toggle_hud(&mut self, cx: &mut Context<Self>) {
        let target = !self.hud_active;
        let task = invoke::<bool>(cx, "set_hud_enabled", json!({ "enabled": target }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(open) => {
                    let _ = this.update(cx, |this, cx| {
                        this.hud_active = open;
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                }
            }
        })
        .detach();
    }

    pub fn hud_snapshot(&self) -> hud::HudSnapshot {
        let mut switch_targets = Vec::new();
        for conv in self.conversations.iter().filter(|c| !c.archived) {
            let active_conv = self.selected.as_deref() == Some(conv.id.as_str());
            if conv.kind == "group" {
                let is_team = active_conv && self.module.as_deref() == Some("team");
                switch_targets.push(hud::HudSwitchTarget {
                    label: format!("{} · 团队", conv.title),
                    conversation_id: conv.id.clone(),
                    agent_id: Some("team".into()),
                    active: is_team,
                });
                if let Some(rooms) = self.rooms_by_group.get(&conv.id) {
                    for r in rooms {
                        switch_targets.push(hud::HudSwitchTarget {
                            label: format!("{} / {}", conv.title, r.name),
                            conversation_id: conv.id.clone(),
                            agent_id: Some(r.agent_id.clone()),
                            active: active_conv && self.module.as_deref() == Some(r.agent_id.as_str()),
                        });
                    }
                }
            } else {
                switch_targets.push(hud::HudSwitchTarget {
                    label: conv.title.clone(),
                    conversation_id: conv.id.clone(),
                    agent_id: None,
                    active: active_conv,
                });
            }
        }

        if let Some(room) = &self.room {
            let runtime = self.runtimes.get(snapshot::base_agent(&room.agent));
            let connected = runtime.is_some_and(|r| r.connection == "connected");
            let busy = data::busy_in(runtime, &room.chat);
            let name = self.member_name(&room.agent);
            let total = room.entries.len();
            let messages = room.entries[total.saturating_sub(12)..]
                .iter()
                .map(|e| hud::HudMessage {
                    author: self.member_name(&e.author),
                    time: data::hm(e.at).to_string(),
                    text: if e.body.is_empty() && data::entry_busy(&e.status) {
                        "正在等待原生输出…".into()
                    } else {
                        e.body.clone()
                    },
                    own: !e.agent && e.author == "user",
                })
                .collect();
            return hud::HudSnapshot {
                title: name.clone(),
                status_line: if busy {
                    format!("{name} 正在回复…")
                } else if connected {
                    format!("{name} 已连接 · 输入消息按 Enter 发送")
                } else {
                    format!("{name} 未连接")
                },
                connected,
                busy,
                attachment_room: Some(room.chat.clone()),
                pending_attachments: self.staged_for(&room.chat).to_vec(),
                messages,
                switch_targets,
            };
        }

        if let (Some(detail), Some(team)) = (&self.detail, &self.team) {
            let brain = detail.project_agent_chats.iter().find(|c| c.agent_id.ends_with("-brain"));
            let (connected, busy, brain_chat) = match brain {
                Some(b) => {
                    let rt = self.runtimes.get(snapshot::base_agent(&b.agent_id));
                    (
                        rt.is_some_and(|r| r.connection == "connected"),
                        data::busy_in(rt, &b.conversation_id),
                        Some(b.conversation_id.clone()),
                    )
                }
                None => (false, false, None),
            };
            let total = team.items.len();
            let messages = team.items[total.saturating_sub(12)..]
                .iter()
                .map(|item| match item {
                    team::Item::Relay { at, relay, .. } => {
                        let (author, text) = match relay {
                            team::Relay::Handoff { to, text } => (format!("{} → {to}", self.leader), text.clone()),
                            team::Relay::Return { who, task, state, .. } => (who.clone(), format!("任务 {task} · {state}")),
                            team::Relay::Note { text } => ("同席".into(), text.clone()),
                        };
                        hud::HudMessage { author, time: data::hm(*at).to_string(), text, own: false }
                    }
                    team::Item::Message { at, own, author, body, .. } => hud::HudMessage {
                        author: author.clone(),
                        time: data::hm(*at).to_string(),
                        text: body.clone(),
                        own: *own,
                    },
                })
                .collect();
            return hud::HudSnapshot {
                title: format!("{} · 团队", detail.conversation.title),
                status_line: if busy {
                    format!("{} 正在处理…", self.leader)
                } else {
                    "团队对话 · 发消息给主脑".into()
                },
                connected,
                busy,
                attachment_room: brain_chat.clone(),
                pending_attachments: brain_chat.as_deref().map(|r| self.staged_for(r).to_vec()).unwrap_or_default(),
                messages,
                switch_targets,
            };
        }

        if let (Some(detail), Some(chat)) = (&self.detail, &self.chat) {
            let direct = detail.conversation.kind == "direct";
            let agent = if direct {
                detail.conversation.members.first().cloned().unwrap_or_default()
            } else {
                String::new()
            };
            let runtime = (!agent.is_empty()).then(|| self.runtimes.get(snapshot::base_agent(&agent))).flatten();
            let connected = if direct {
                runtime.is_some_and(|r| r.connection == "connected")
            } else {
                chat.participants.len() >= 2
                    && chat.participants.iter().all(|id| {
                        self.runtimes.get(snapshot::base_agent(id)).is_some_and(|r| r.connection == "connected")
                    })
            };
            let busy = if direct {
                data::busy_in(runtime, &chat.conversation)
            } else {
                chat.discussion.as_ref().is_some_and(|d| matches!(d.status.as_str(), "running" | "cancelling"))
            };
            let total = chat.entries.len();
            let messages = chat.entries[total.saturating_sub(12)..]
                .iter()
                .map(|e| hud::HudMessage {
                    author: self.member_name(&e.author),
                    time: data::hm(e.at).to_string(),
                    text: if e.body.is_empty() && data::entry_busy(&e.status) {
                        "正在等待回复…".into()
                    } else {
                        e.body.clone()
                    },
                    own: !e.agent && e.author == "user",
                })
                .collect();
            return hud::HudSnapshot {
                title: detail.conversation.title.clone(),
                status_line: if busy {
                    "正在等待回复…".into()
                } else if connected {
                    "已连接 · 输入消息按 Enter 发送".into()
                } else {
                    "未连接 · 返回主窗口连接后发送".into()
                },
                connected,
                busy,
                attachment_room: Some(chat.conversation.clone()),
                pending_attachments: self.staged_for(&chat.conversation).to_vec(),
                messages,
                switch_targets,
            };
        }

        hud::HudSnapshot {
            title: "同席 HUD".into(),
            status_line: self
                .boot_error
                .clone()
                .unwrap_or_else(|| "同席工作空间已就绪（暂无打开的会话）".into()),
            connected: false,
            busy: false,
            attachment_room: None,
            pending_attachments: Vec::new(),
            messages: Vec::new(),
            switch_targets,
        }
    }

    pub fn send_from_hud(&mut self, text: String, cx: &mut Context<Self>) -> Result<(), String> {
        let trimmed = text.trim().to_string();
        if let Some(room) = &self.room {
            let (agent, chat, sending) = (room.agent.clone(), room.chat.clone(), room.sending);
            if sending {
                return Err("正在发送中…".into());
            }
            let staged = self.staged_for(&chat).to_vec();
            if trimmed.is_empty() && staged.is_empty() {
                return Ok(());
            }
            let base = snapshot::base_agent(&agent).to_string();
            let runtime = self.runtimes.get(&base);
            if runtime.map_or(true, |r| r.connection != "connected") {
                return Err(format!("请先连接{}", self.member_name(&agent)));
            }
            if data::busy_in(runtime, &chat) {
                return Err(format!("{} 正在回复，请稍候或先停止", self.member_name(&agent)));
            }
            let content = attachments::compose_message(&staged, &trimmed);
            let task = invoke::<RunRecord>(
                cx,
                format!("send_{}_message", harness_key(&agent)),
                json!({ "conversationId": chat, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }),
            );
            if let Some(r) = self.room.as_mut() {
                r.sending = true;
            }
            cx.notify();
            cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(r) = this.room.as_mut() {
                        r.sending = false;
                    }
                    match res {
                        Ok(_) => {
                            this.clear_sent_attachments(&chat, &staged);
                            this.reload_room(cx);
                        }
                        Err(e) => this.toast(e, true, cx),
                    }
                    cx.notify();
                });
            })
            .detach();
            return Ok(());
        }

        if let (Some(detail), Some(team)) = (self.detail.clone(), self.team.as_ref()) {
            if team.sending || detail.conversation.archived {
                return Err("当前无法发送".into());
            }
            let brain = detail
                .project_agent_chats
                .iter()
                .find(|c| c.agent_id.ends_with("-brain"))
                .cloned()
                .ok_or_else(|| format!("项目里还没有能当{}的成员", self.leader))?;
            let agent = snapshot::base_agent(&brain.agent_id).to_string();
            let chat = brain.conversation_id.clone();
            let staged = self.staged_for(&chat).to_vec();
            if trimmed.is_empty() && staged.is_empty() {
                return Ok(());
            }
            if self.runtimes.get(&agent).map_or(true, |r| r.connection != "connected") {
                return Err(format!("请先连接{}", self.global_name(&agent)));
            }
            let content = attachments::compose_message(&staged, &trimmed);
            let task = invoke::<serde_json::Value>(
                cx,
                format!("send_{}_message", harness_key(&agent)),
                json!({ "conversationId": chat, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }),
            );
            if let Some(t) = self.team.as_mut() {
                t.sending = true;
            }
            cx.notify();
            cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(t) = this.team.as_mut() {
                        t.sending = false;
                    }
                    match res {
                        Ok(_) => {
                            this.clear_sent_attachments(&chat, &staged);
                            this.reload_detail(cx);
                        }
                        Err(e) => this.toast(e, true, cx),
                    }
                    cx.notify();
                });
            })
            .detach();
            return Ok(());
        }

        if let (Some(detail), Some(chat)) = (self.detail.clone(), self.chat.clone()) {
            if chat.sending || detail.conversation.archived {
                return Err("当前会话已归档或正在发送".into());
            }
            let room = detail.conversation.id.clone();
            let staged = self.staged_for(&room).to_vec();
            if trimmed.is_empty() && staged.is_empty() {
                return Ok(());
            }
            let content = attachments::compose_message(&staged, &trimmed);
            if detail.conversation.kind == "direct" {
                let agent = detail.conversation.members.first().cloned().unwrap_or_default();
                let base = snapshot::base_agent(&agent).to_string();
                if self.runtimes.get(&base).map_or(true, |r| r.connection != "connected") {
                    return Err(format!("请先连接{}", self.member_name(&agent)));
                }
                let task = invoke::<RunRecord>(
                    cx,
                    format!("send_{}_message", harness_key(&agent)),
                    json!({ "conversationId": room, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }),
                );
                if let Some(c) = self.chat.as_mut() {
                    c.sending = true;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = task.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(c) = this.chat.as_mut() {
                            c.sending = false;
                        }
                        match res {
                            Ok(_) => {
                                this.clear_sent_attachments(&room, &staged);
                                this.reload_detail(cx);
                            }
                            Err(e) => this.toast(e, true, cx),
                        }
                        cx.notify();
                    });
                })
                .detach();
            } else {
                let task = invoke::<Discussion>(
                    cx,
                    "start_discussion",
                    json!({
                        "conversationId": room,
                        "messageId": uuid::Uuid::new_v4().to_string(),
                        "content": content,
                        "participants": chat.participants,
                        "rounds": chat.rounds
                    }),
                );
                if let Some(c) = self.chat.as_mut() {
                    c.sending = true;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = task.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(c) = this.chat.as_mut() {
                            c.sending = false;
                        }
                        match res {
                            Ok(job) => {
                                this.clear_sent_attachments(&room, &staged);
                                this.adopt_discussion(job, cx);
                                this.reload_detail(cx);
                            }
                            Err(e) => this.toast(e, true, cx),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            return Ok(());
        }

        Err("请先在主窗口选择一个会话".into())
    }

    pub fn stop_from_hud(&mut self, cx: &mut Context<Self>) {
        if self.room.is_some() {
            self.stop_room(cx);
        } else if let Some(detail) = &self.detail {
            if self.team.is_some() {
                if let Some(brain) = detail.project_agent_chats.iter().find(|c| c.agent_id.ends_with("-brain")).cloned() {
                    self.stop_team(brain.agent_id, brain.conversation_id, cx);
                }
            } else if self.chat.is_some() {
                self.stop_chat(cx);
            }
        }
    }

    pub fn switch_from_hud(&mut self, conv_id: String, agent: Option<String>, cx: &mut Context<Self>) {
        let main_win = self.main_window;
        cx.spawn(async move |_, cx| {
            let _ = main_win.update(cx, |root, window, cx| {
                let Ok(hub) = root.downcast::<Hub>() else {
                    return;
                };
                hub.update(cx, |this, cx| match agent {
                    Some(module) => this.select_module(conv_id, module, window, cx),
                    None => this.select_conversation(conv_id, window, cx),
                });
            });
        })
        .detach();
    }
}

fn extract_win32_hwnd(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            return win32.hwnd.get();
        }
    }
    0
}

fn clear_openviking_env() {
    // 不把启动同席那个环境里的 OpenViking 身份（例如从 Claude Code 里重启同席时继承的
    // OPENVIKING_API_KEY）传给成员：各成员只读自己的 ovcli.conf 配置。
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_ascii_uppercase().starts_with("OPENVIKING_") {
            std::env::remove_var(name);
        }
    }
}

fn try_serve_project_chat_tools(raw_args: &[std::ffi::OsString]) -> bool {
    if !raw_args.get(1).is_some_and(|arg| arg == "--project-chat-tools") {
        return false;
    }
    let result = if raw_args.len() == 4 {
        project_tools::serve_project_chat(
            std::path::Path::new(&raw_args[2]),
            &raw_args[3].to_string_lossy(),
        )
    } else {
        Err("项目 Agent 私聊工具启动参数无效".into())
    };
    if result.is_err() {
        std::process::exit(1);
    }
    true
}

fn main() {
    clear_openviking_env();
    let raw_args: Vec<_> = std::env::args_os().collect();
    if try_serve_project_chat_tools(&raw_args) {
        return;
    }

    let started = Instant::now();
    log(format!("---- 启动 epoch {}", epoch_ms()));
    std::panic::set_hook(Box::new(|info| log(format!("panic: {info}\n{}", std::backtrace::Backtrace::force_capture()))));
    let args = args();
    let use_in_process = args.in_process
        || args.data_dir.is_some()
        || (args.gateway.is_none() && !args.explicit_db);

    let (backend, in_process): (Arc<dyn transport::Backend>, Option<InProcessHost>) = if use_in_process {
        let directory = gpui_shell::resolve_data_dir(args.data_dir.as_deref())
            .expect("无法解析数据目录");
        let mut instance_lock = match gpui_shell::acquire_single_instance(&directory) {
            Ok(gpui_shell::InstanceAcquire::Primary(lock)) => lock,
            Ok(gpui_shell::InstanceAcquire::SecondarySignaled) => return,
            Err(error) => panic!("初始化单实例互斥量失败：{error}"),
        };
        let events = events::EventBus::new();
        let shell = GpuiShell::new();
        let core = Core::boot(directory, events, shell.clone()).expect("启动后端核心失败");
        shell.attach_core(&core);
        let focus_shell = shell.clone();
        instance_lock.start_focus_listener(core.shutdown.clone(), move || {
            focus_shell.focus_main_window();
        });
        shell.set_instance_lock(instance_lock);
        remote_gateway::init(&core, embedded_or_empty_assets()).expect("初始化远程网关失败");
        restore_cli_handoffs(&core);
        (Arc::new(transport::CoreBackend::new(core.clone())), Some(InProcessHost { core, shell }))
    } else {
        (remote_or_snapshot_backend(&args), None)
    };

    let cleanup = in_process.clone();
    gpui_kit::application().with_assets(ui::Assets).run(move |cx| {
        gpui_kit::init(cx);
        let tray_guard: Rc<std::cell::RefCell<Option<tray::TrayRuntime>>> =
            Rc::new(std::cell::RefCell::new(None));
        let main_win_cell = if let Some(host) = in_process.clone() {
            let cell = host.shell.install_ui_channel(cx);
            cx.set_global(host.clone());
            *tray_guard.borrow_mut() = tray::install(
                true,
                Arc::clone(&host.core),
                Arc::clone(&host.shell),
                cx,
            );
            let tray_on_quit = Rc::clone(&tray_guard);
            cx.on_app_quit(move |_| {
                drop(tray_on_quit.borrow_mut().take());
                host.core.shutdown();
                host.shell.release_instance_lock();
                async {}
            })
            .detach();
            Some(cell)
        } else {
            None
        };
        transport::install(backend, cx);
        let theme = Theme::global_mut(cx);
        theme.font_family = SANS.into();
        theme.font_size = px(14.);
        // 输入框占位字的颜色（gpui-kit 全局只有这一个）：取输入区的 #a2acba，侧栏搜索框网页里是 #989ca2。
        theme.colors.muted_foreground = rgb(0xa2acba).into();
        // 用户截图是约 965×818（@125%）的窗口裁出来的；这台屏幕逻辑宽只有 960，取 960×818。
        let bounds = Bounds::centered(None, size(px(960.), px(818.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // 不要系统标题栏：同席自己画窗口按钮，顶部（logo 一块、会话头）拖动窗口。
            titlebar: Some(TitlebarOptions { title: Some("同席".into()), appears_transparent: true, ..Default::default() }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            let host_copy = cx.try_global::<InProcessHost>().cloned();
            if let Some(host) = &host_copy {
                host.shell.set_main_hwnd(extract_win32_hwnd(window));
                if let Some(cell) = &main_win_cell {
                    cell.set(Some(gpui_kit::Window::window_handle(window)));
                }
                let core = host.core.clone();
                let shell = host.shell.clone();
                window.on_window_should_close(cx, move |_, _| {
                    if shell.is_exiting() {
                        true
                    } else {
                        core.request_quit();
                        false
                    }
                });
            }
            let hub = cx.new(|cx| Hub::new(&args, started, window, cx));
            if let Some(host) = host_copy {
                hud::install(host.core, host.shell, hub.downgrade(), cx);
            }
            hub
        })
        .detach();
        cx.on_window_closed(|cx, _| { if cx.windows().is_empty() { cx.quit(); } }).detach();
    });

    if let Some(host) = cleanup {
        host.core.shutdown();
        host.shell.release_instance_lock();
        let code = host.shell.exit_code();
        if code != 0 {
            std::process::exit(code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decide_backdrop_action, parse_args, BackdropAction};

    #[test]
    fn cli_mode_selection_keeps_gateway_and_snapshot_while_defaulting_to_in_process() {
        let default_args = parse_args(Vec::<String>::new());
        assert!(!default_args.explicit_db && default_args.gateway.is_none());

        let data_dir_args = parse_args(["--data-dir", r"D:\tmp\hub"]);
        assert_eq!(data_dir_args.data_dir, Some(std::path::PathBuf::from(r"D:\tmp\hub")));

        let gw_args = parse_args(["--gateway", "http://127.0.0.1:47680", "--token", "abc"]);
        assert!(gw_args.gateway.is_some() && !gw_args.in_process);

        let db_args = parse_args(["--db", r"D:\tmp\copy.db"]);
        assert!(db_args.explicit_db && db_args.gateway.is_none());
    }

    #[test]
    fn backdrop_resize_uses_stale_cache_and_debounces_async_compose() {
        assert_eq!(
            decide_backdrop_action(None, None, (960, 818)),
            BackdropAction::ComposeSync
        );
        assert_eq!(
            decide_backdrop_action(Some((960, 818)), None, (960, 818)),
            BackdropAction::Hit
        );
        assert_eq!(
            decide_backdrop_action(Some((960, 818)), None, (1024, 840)),
            BackdropAction::UseStaleAndSchedule { schedule: true }
        );
        // 同一新尺寸的中间重绘不重复起定时器。
        assert_eq!(
            decide_backdrop_action(Some((960, 818)), Some((1024, 840)), (1024, 840)),
            BackdropAction::UseStaleAndSchedule { schedule: false }
        );
        // 拖到新尺寸重新调度，取消旧防抖任务。
        assert_eq!(
            decide_backdrop_action(Some((960, 818)), Some((1024, 840)), (1100, 880)),
            BackdropAction::UseStaleAndSchedule { schedule: true }
        );
    }

    #[test]
    fn drag_areas_never_wrap_header_actions_or_sidebar_buttons() {
        let ui_src = include_str!("ui.rs");
        let page_header_src = ui_src.split("pub fn page_header(").nth(1).unwrap().split("pub fn title_block(").next().unwrap();
        // 外层 chat-header 不得挂 Drag，只有 chat-header-drag 包裹 heading 才挂 Drag。
        let outer_header = page_header_src.split("chat-header-drag").next().unwrap();
        assert!(!outer_header.contains("WindowControlArea::Drag"), "outer page_header must not carry Drag");
        let after_drag = page_header_src.split("WindowControlArea::Drag").nth(1).unwrap();
        assert!(after_drag.contains(".child(heading)") && after_drag.contains(".child(actions)"));

        let sidebar_src = include_str!("sidebar.rs");
        let brand_src = sidebar_src.split(r#".id("brand")"#).nth(1).unwrap().split(r#".id("conversations")"#).next().unwrap();
        // #brand 外层和按钮自身不得在 Drag 内，Drag 只在 brand-drag 与 brand-drag-spacer 上。
        let before_brand_drag = brand_src.split(r#".id("brand-drag")"#).next().unwrap();
        assert!(!before_brand_drag.contains("WindowControlArea::Drag"));
        let app_version_segment = brand_src.split(r#".id("app-version")"#).nth(1).unwrap().split(r#".id("brand-drag-spacer")"#).next().unwrap();
        assert!(!app_version_segment.contains("WindowControlArea::Drag"));
        let new_conv_segment = brand_src.split(r#".id("new-conversation")"#).nth(1).unwrap().split(r#".child(icon("search""#).next().unwrap();
        assert!(!new_conv_segment.contains("WindowControlArea::Drag"));
    }
}
