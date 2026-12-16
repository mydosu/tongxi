//! 同席新桌面前端（GPUI）。照 src/ 的 TS 源码一比一移植：状态和流程照 main.ts，页面照各自的 ts 文件，样式照三份 CSS。
//! 数据只走 transport（invoke / listen）：默认进程内直连 `tongxi_core::core::Core`，也兼容 `--gateway` 网关或 `--db` 只读副本。
//!
//! 用法：local-agent-hub.exe [--in-process --data-dir 目录] [--gateway http://地址:端口 --token-db 那份库的 hub.db | --token 令牌] [--db 副本路径]
//!                       [--veil 0-100] [--open 会话id] [--scroll-to 条号] [--autoscroll] [--switch-test]
#![windows_subsystem = "windows"]

mod motion;
mod attachments;
mod backdrop;
mod brain_jobs;
mod chat;
mod data;
mod dialogs;
mod gpui_shell;
mod hud;
mod inquiries;
mod math;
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
    collections::{HashMap, HashSet},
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

const DEFAULT_DB: &str = r"D:\AI\tongxi\_tmp\gpui\test-data\hub.db";
const BRAND: &str = include_str!("../../src/assets/brand.svg");
const BACKDROP_DEBOUNCE_MS: u64 = 80;
const SEARCH_DEBOUNCE_MS: u64 = 180;
const BTN_TRANSITION_MS: f32 = 450.0;

/// 并发世代号校验：只有与当前最新世代一致的响应才允许落地（G-004 / G-009）。
pub fn should_apply_generation(current: u64, incoming: u64) -> bool {
    current == incoming
}

/// 全局 Esc 键的逐层状态快照（纯数据，便于单测验证优先级，G-005）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EscapeSnapshot {
    pub inline_renaming: bool,
    pub transient_menu_open: bool,
    pub modal_open: bool,
    pub member_panel_open: bool,
    pub active_reply_busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscAction {
    CancelInlineRename,
    CloseTransientMenu,
    CloseModal,
    CloseMemberPanel,
    StopActiveReply,
    None,
}

/// 按同席交互层级决定按 `Esc` 应该执行哪一步（G-005）：
/// 行内改名取消 → 瞬态菜单/浮层下拉关闭 → 顶层模态弹窗关闭 → 成员面板收起 → 停止当前正在回复。
pub fn resolve_escape_action(s: EscapeSnapshot) -> EscAction {
    if s.inline_renaming {
        EscAction::CancelInlineRename
    } else if s.transient_menu_open {
        EscAction::CloseTransientMenu
    } else if s.modal_open {
        EscAction::CloseModal
    } else if s.member_panel_open {
        EscAction::CloseMemberPanel
    } else if s.active_reply_busy {
        EscAction::StopActiveReply
    } else {
        EscAction::None
    }
}

fn modal_dropdown_open(
    dialog: Option<&dialogs::ActiveDialog>,
    companion: Option<&services_page::CompanionDraft>,
) -> bool {
    let dialog_dd = match dialog {
        Some(dialogs::ActiveDialog::ProjectBinding(m)) => {
            m.project_dropdown_open || m.coordinator_dropdown_open || m.open_picker_dd.is_some()
        }
        Some(dialogs::ActiveDialog::GroupDiscussion(m)) => m.rounds_open,
        Some(dialogs::ActiveDialog::SessionModel(m)) => m.open_dropdown.is_some(),
        _ => false,
    };
    dialog_dd || companion.is_some_and(|m| m.key_dropdown_open)
}

fn close_modal_dropdowns(
    dialog: Option<&mut dialogs::ActiveDialog>,
    companion: Option<&mut services_page::CompanionDraft>,
) {
    match dialog {
        Some(dialogs::ActiveDialog::ProjectBinding(m)) => {
            m.project_dropdown_open = false;
            m.coordinator_dropdown_open = false;
            m.open_picker_dd = None;
        }
        Some(dialogs::ActiveDialog::GroupDiscussion(m)) => m.rounds_open = false,
        Some(dialogs::ActiveDialog::SessionModel(m)) => m.open_dropdown = None,
        _ => {}
    }
    if let Some(m) = companion {
        m.key_dropdown_open = false;
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct CliHandoffItem {
    conversation_id: String,
    agent_id: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct CliReturnedEvent {
    conversation_id: String,
    agent_id: String,
    imported: usize,
}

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
    // 仅在显式设置 AGENT_HUB_GPUI_LOG 时写调试日志文件，避免默认写硬编码开发路径（G-060）。
    let Ok(path) = std::env::var("AGENT_HUB_GPUI_LOG") else { return };
    if path.trim().is_empty() { return; }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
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
    /// 全局待答私聊提问列表（1s 轮询 pending_chat_questions，G-001）。
    pub pending_questions: Vec<PendingChatQuestion>,
    noticed_questions: HashSet<String>,
    question_poll_busy: bool,
    question_poll_started: bool,
    questions_fetched: Option<(String, Instant)>,
    /// 已移交外部 CLI 的 (conversation_id, base_agent_id) 集合（G-003）。
    pub cli_handoffs: HashSet<(String, String)>,
    /// 私聊 / 成员会话的右键菜单、作答弹窗、收回确认（G-001 / G-003 / G-015），Esc 先关它们。
    pub chat_overlay: chat::OverlayState,
    /// 并发防乱序世代号与搜索防抖序号（G-004 / G-009）。
    pub list_generation: u64,
    pub detail_generation: u64,
    search_debounce_seq: u64,
    /// discussion-state 版本号与各会话运行收尾去重状态（G-004）。
    pub discussion_revision: u64,
    last_final_runs: HashMap<String, String>,
    last_final_seeded: HashSet<String>,
    project_chat_refresh_stamp: HashMap<String, String>,
    update_timer_started: bool,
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
    pub motion: motion::MotionController,
    pub thumbs: Entity<Thumbs>,
    pub scroller: Entity<MessageScrollerState>,
    pub input: Entity<TextareaState>,
    pub search: Entity<InputState>,
    pub sidebar_scroll: ScrollHandle,
    pub sidebar_scrolled: bool,
    pub faces: HashMap<String, Rc<Face>>,
    pub btn: Hsla,
    pub btn_soft: Hsla,
    btn_from: Hsla,
    btn_target: Hsla,
    btn_anim_start: Option<Instant>,
    pulse_frame_pending: bool,
    pub brand: ImageSource,
    pub theme_id: String,
    pub theme_veil: f32,
    /// 自定义横图画面位置（0..100，默认 30，G-024）与视觉保护标记（G-055）。
    pub theme_focus: f32,
    pub theme_pastel: bool,
    pub theme_tinted: bool,
    /// 用户拖拽记忆的输入框高度（hub.composerHeight，G-027）。
    pub composer_height: Option<f32>,
    picture: Option<RgbaImage>,
    mode: Mode,
    veil: Veil,
    backdrop: Option<((Size<Pixels>, f32, u64), Arc<RenderImage>)>,
    backdrop_version: u64,
    backdrop_seq: u64,
    backdrop_pending: Option<(Size<Pixels>, f32, u64)>,
    modal_backdrop: Option<((Size<Pixels>, f32, u64), Arc<RenderImage>)>,
    modal_backdrop_seq: u64,
    modal_backdrop_pending: Option<(Size<Pixels>, f32, u64)>,
    // ---- 测量 ----
    started: Instant,
    first_frame: bool,
    pub switching: Option<Instant>,
    open_arg: Option<String>,
    scroll_to: Option<usize>,
    autoscroll: bool,
    switch_test: bool,
    auto: Option<Auto>,
    pub focus_handle: FocusHandle,
    pub search_box_pressed: bool,
    _subscriptions: Vec<Subscription>,
}

impl Hub {
    fn new(args: &Args, started: Instant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let input = cx.new(|cx| TextareaState::new(window, cx).submit_on_enter(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索会话或消息"));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let thumbs = cx.new(|_| Thumbs(Default::default()));
        let subscriptions = vec![
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                // 窗口失焦时关闭右键菜单（G-028）。
                if !window.is_window_active() {
                    this.close_context_menu(cx);
                }
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                // Enter 发送、Shift+Enter 换行；过滤 Ctrl/Alt/Meta 组合键避免误发（G-059）。
                InputEvent::PressEnter { shift: false, .. } => {
                    let mods = window.modifiers();
                    if !mods.control && !mods.alt && !mods.platform && !mods.function {
                        this.submit_input(window, cx);
                    }
                }
                InputEvent::Change => this.sync_draft(cx),
                _ => {}
            }),
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.schedule_search_refresh(window, cx);
                    cx.notify();
                }
            }),
        ];
        let default_btn = hsla(248. / 360., 0.34, 0.64, 1.);
        let composer_height = prefs::get(ui::COMPOSER_HEIGHT_KEY)
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|h| h.is_finite() && *h >= ui::COMPOSER_MIN_H)
            .map(|h| h.clamp(ui::COMPOSER_MIN_H, ui::COMPOSER_DRAG_MAX_H));
        let mut hub = Self {
            agents: Vec::new(), info: AppInfo::default(), leader: "Leader".into(), conversations: Vec::new(), own: OwnAvatars::default(),
            rooms_by_group: HashMap::new(), projects: HashMap::new(), open_inquiries: HashMap::new(), live_brain_jobs: HashMap::new(),
            inquiries: Default::default(), brain_jobs: Default::default(), services: Default::default(), theme_picker: Default::default(),
            dialogs: Default::default(), member_panel: Default::default(), native_sessions: Default::default(),
            archived_filter: false, renaming_conv: None,
            runtimes: HashMap::new(), detail: None, room: None,
            team: None, chat: None, discussions_latest: None,
            pending_questions: Vec::new(), noticed_questions: HashSet::new(), question_poll_busy: false, question_poll_started: false, questions_fetched: None,
            cli_handoffs: HashSet::new(),
            chat_overlay: Default::default(),
            list_generation: 0, detail_generation: 0, search_debounce_seq: 0,
            discussion_revision: 0, last_final_runs: HashMap::new(), last_final_seeded: HashSet::new(), project_chat_refresh_stamp: HashMap::new(),
            update_timer_started: false,
            screen: Screen::Chat, selected: prefs::get("hub.selected").filter(|s| !s.is_empty()), module: None, expanded: None, filter: Filter::All, booted: false, boot_error: None,
            toast: None, shared: Default::default(), wrapping: Default::default(),
            pending_attachments: HashMap::new(), staging_attachments: HashMap::new(),
            hud_active: false, main_window: gpui_kit::Window::window_handle(window),
            motion: motion::MotionController::new(Instant::now()),
            thumbs, scroller, input, search, sidebar_scroll: ScrollHandle::new(), sidebar_scrolled: false, faces: HashMap::new(),
            btn: default_btn, btn_soft: hsla(0., 0., 1., 0.64), btn_from: default_btn, btn_target: default_btn, btn_anim_start: None, pulse_frame_pending: false,
            brand: ui::svg_image(BRAND).expect("brand.svg"),
            theme_id: "chenwu".into(), theme_veil: 50., theme_focus: 30.0, theme_pastel: true, theme_tinted: false,
            composer_height,
            picture: None, mode: Mode::Cover, veil: backdrop::veil_at(50.), backdrop: None, backdrop_version: 0, backdrop_seq: 0, backdrop_pending: None, modal_backdrop: None, modal_backdrop_seq: 0, modal_backdrop_pending: None,
            started, first_frame: false, switching: None, open_arg: args.open.clone(), scroll_to: args.scroll_to, autoscroll: args.autoscroll, switch_test: args.switch_test,
            auto: None, focus_handle, search_box_pressed: false, _subscriptions: subscriptions,
        };
        hub.listen_events(cx);
        hub.load_theme(args.veil, cx);
        hub.boot(window, cx);
        hub
    }

    pub fn toast(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let raw: SharedString = text.into();
        let relabeled: SharedString = ui::relabel(raw.as_ref(), &self.leader).into();
        let seq = self.toast.as_ref().map_or(1, |t| t.2 + 1);
        self.motion.close_overlay("toast");
        self.toast = Some((relabeled, error, seq));
        cx.notify();
        // 4.2 秒后收起（main.ts 的 toast）。
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(4200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|t| t.2 == seq) {
                    this.toast = None;
                    this.motion.close_overlay("toast");
                    cx.notify();
                }
            });
        }).detach();
    }

    /// 启动 450ms 按钮色平滑过渡（theme.css:1017-1019，G-026）。
    pub fn set_target_btn(&mut self, target: Hsla, now: Instant) {
        self.btn_from = self.btn;
        self.btn_target = target;
        self.btn_anim_start = Some(now);
    }

    fn compute_btn_soft(btn: Hsla) -> Hsla {
        let b = Rgba::from(btn);
        let mix = |c: f32| (c * 0.2 + 0.55 * 0.8) / 0.64;
        Rgba { r: mix(b.r), g: mix(b.g), b: mix(b.b), a: 0.64 }.into()
    }

    fn tick_btn_transition(&mut self, now: Instant) {
        let Some(start) = self.btn_anim_start else { return };
        let t = now.saturating_duration_since(start).as_secs_f32() * 1000.0 / BTN_TRANSITION_MS;
        if t >= 1.0 {
            self.btn = self.btn_target;
            self.btn_soft = Self::compute_btn_soft(self.btn);
            self.btn_anim_start = None;
            return;
        }
        let e = motion::ease_tongxi(t);
        let a = Rgba::from(self.btn_from);
        let b = Rgba::from(self.btn_target);
        let cur: Hsla = Rgba {
            r: motion::lerp(a.r, b.r, e),
            g: motion::lerp(a.g, b.g, e),
            b: motion::lerp(a.b, b.b, e),
            a: motion::lerp(a.a, b.a, e),
        }.into();
        self.btn = cur;
        self.btn_soft = Self::compute_btn_soft(cur);
    }

    /// 持久化用户拖拽的输入框高度（`None` 表示双击恢复默认并移除键，G-027）。
    #[allow(dead_code)]
    pub fn set_composer_height(&mut self, height: Option<f32>, cx: &mut Context<Self>) {
        match height {
            Some(h) if h.is_finite() => {
                let clamped = h.clamp(ui::COMPOSER_MIN_H, ui::COMPOSER_DRAG_MAX_H);
                self.composer_height = Some(clamped);
                prefs::set(ui::COMPOSER_HEIGHT_KEY, &format!("{clamped:.0}"));
            }
            _ => {
                self.composer_height = None;
                prefs::remove(ui::COMPOSER_HEIGHT_KEY);
            }
        }
        cx.notify();
    }

    /// 主题浓淡或画面位置变化后触发异步去抖重合成（保留旧图不卡主线程，G-024 / G-056）。
    #[allow(dead_code)]
    pub fn request_backdrop_refresh(&mut self, cx: &mut Context<Self>) {
        self.backdrop_version = self.backdrop_version.wrapping_add(1);
        cx.notify();
    }

    /// 查询某会话是否已移交外部 CLI（G-003）。
    #[allow(dead_code)]
    pub fn is_handed_off(&self, agent_id: &str, conv_id: &str) -> bool {
        self.cli_handoffs.contains(&(conv_id.to_string(), snapshot::base_agent(agent_id).to_string()))
    }

    /// 同一成员在当前项目开了多个会话时的角标编号（main.ts seatNumber，G-031）。
    #[allow(dead_code)]
    pub fn seat_number(&self, id: &str) -> Option<String> {
        if native_sessions::is_seat(id) {
            let slot = native_sessions::seat_slot(id);
            return (!slot.is_empty()).then(|| slot.to_string());
        }
        let has_extra = self.detail.as_ref().is_some_and(|d| {
            d.project_agent_chats.iter().any(|c| {
                native_sessions::is_seat(&c.agent_id)
                    && !native_sessions::is_brain(&c.agent_id)
                    && snapshot::base_agent(&c.agent_id) == id
            })
        });
        has_extra.then(|| "1".to_string())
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

    /// 成员头像（缓存解码结果；main.ts 的 avatar，含 7 色 accent，G-031）。
    pub fn agent_face(&mut self, id: &str) -> Rc<Face> {
        let base = snapshot::base_agent(id).to_string();
        if let Some(f) = self.faces.get(&base) { return f.clone(); }
        let agent = self.agents.iter().find(|a| a.id == base);
        let f = Rc::new(ui::face_with_accent(
            agent.and_then(|a| a.avatar.as_deref()),
            &self.global_name(&base),
            agent.map(|a| a.accent.as_str()),
        ));
        self.faces.insert(base, f.clone());
        f
    }
    pub fn conversation_face(&mut self, id: &str) -> Option<Rc<Face>> {
        let key = format!("conversation:{id}");
        if let Some(f) = self.faces.get(&key) { return Some(f.clone()); }
        let f = Rc::new(ui::group_face_of(Some(self.own.conversations.get(id)?)));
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

    // ---------- 启动（main.ts 的 boot，G-001 / G-002 / G-003） ----------

    pub fn boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.boot_error = None;
        cx.notify();
        let statuses: Vec<_> = HARNESSES.iter().map(|(_, key)| invoke::<RuntimeSnapshot>(cx, format!("{key}_status"), json!({}))).collect();
        let (agents, info, own, leader, discussion, handoffs) = (
            invoke::<Vec<Agent>>(cx, "list_agents", json!({})),
            invoke::<AppInfo>(cx, "app_info", json!({})),
            invoke::<OwnAvatars>(cx, "own_avatars", json!({})),
            invoke::<String>(cx, "leader_name", json!({})),
            invoke::<Option<Discussion>>(cx, "discussion_status", json!({})),
            invoke::<Vec<CliHandoffItem>>(cx, "cli_handoffs", json!({})),
        );
        cx.spawn_in(window, async move |this, cx| {
            let t = Instant::now();
            let result: transport::Result<()> = async {
                let mut snaps = Vec::new();
                for s in statuses { snaps.push(s.await?); }
                let (agents, info, own, leader) = (agents.await?, info.await?, own.await?, leader.await?);
                let discussion = discussion.await.ok().flatten();
                let handoffs = handoffs.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    for ((agent, _), snap) in HARNESSES.iter().zip(snaps) {
                        this.seed_runtime_snapshot(agent, snap);
                    }
                    (this.agents, this.info, this.own, this.leader) = (agents, info, own, leader);
                    if let Some(job) = discussion {
                        this.discussions_latest = Some(job);
                    }
                    this.adopt_cli_handoffs(handoffs, cx);
                    cx.notify();
                }).ok();
                Ok(())
            }.await;
            log(format!("boot 基础数据 {:.1}ms", t.elapsed().as_secs_f32() * 1000.0));
            match result {
                Err(e) => { let _ = this.update(cx, |this, cx| { this.boot_error = Some(e); cx.notify(); }); }
                Ok(()) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.refresh_list(true, window, cx);
                        this.start_question_polling(cx);
                        if transport::supports_desktop_only(cx) {
                            this.start_silent_update_checks(cx);
                            if this.info.autoconnect != Some(false) {
                                this.auto_connect_on_boot(window, cx);
                            }
                        }
                    });
                }
            }
        }).detach();
    }

    /// 180ms 防抖触发后端搜索（main.ts #search input，G-009）。
    fn schedule_search_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_debounce_seq = self.search_debounce_seq.wrapping_add(1);
        let seq = self.search_debounce_seq;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(SEARCH_DEBOUNCE_MS)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.search_debounce_seq == seq {
                    this.refresh_list(false, window, cx);
                }
            });
        }).detach();
    }

    /// 1s 周期拉取待答私聊提问，驱动侧栏角标、底部提示条与新问题 toast（main.ts:1938-1963，G-001）。
    fn start_question_polling(&mut self, cx: &mut Context<Self>) {
        if self.question_poll_started {
            return;
        }
        self.question_poll_started = true;
        cx.spawn(async move |this, cx| {
            loop {
                let _ = this.update(cx, |this, cx| this.poll_pending_questions_once(cx));
                cx.background_executor().timer(Duration::from_millis(1000)).await;
            }
        }).detach();
    }

    pub fn poll_pending_questions_once(&mut self, cx: &mut Context<Self>) {
        if self.question_poll_busy {
            return;
        }
        self.question_poll_busy = true;
        let task = invoke::<Option<Vec<PendingChatQuestion>>>(cx, "pending_chat_questions", json!({}));
        cx.spawn(async move |this, cx| {
            let latest = task.await.ok().flatten().unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.question_poll_busy = false;
                let changed = this.pending_questions.len() != latest.len()
                    || this.pending_questions.iter().zip(&latest).any(|(a, b)| {
                        a.id != b.id || a.conversation_id != b.conversation_id || a.agent_id != b.agent_id || a.group_id != b.group_id
                    });
                let unseen = latest.iter().find(|q| !this.noticed_questions.contains(&q.id)).cloned();
                this.pending_questions = latest;
                if let Some(q) = unseen {
                    this.noticed_questions.insert(q.id);
                    let who = this.member_name(&q.agent_id);
                    this.toast(format!("{who} 等待你的回答；请打开对应会话点击“回答”"), false, cx);
                }
                if changed {
                    cx.notify();
                }
                if this.screen == Screen::Chat {
                    let target_id = if let Some(room) = &this.room {
                        Some((room.chat.clone(), true))
                    } else if let Some(detail) = &this.detail {
                        (detail.conversation.kind == "direct").then(|| (detail.conversation.id.clone(), false))
                    } else {
                        None
                    };
                    if let Some((id, is_room)) = target_id {
                        let unsettled = if is_room {
                            this.room.as_ref().is_some_and(|r| r.detail.chat_questions.iter().any(|q| q.status == "pending" || q.delivery == "queued"))
                        } else {
                            this.detail.as_ref().is_some_and(|d| d.chat_questions.iter().any(|q| q.status == "pending" || q.delivery == "queued"))
                        };
                        let stale = this.questions_fetched.as_ref().map_or(true, |(prev, at)| {
                            prev != &id || at.elapsed() > Duration::from_secs(30)
                        });
                        if changed || unsettled || stale {
                            this.questions_fetched = Some((id.clone(), Instant::now()));
                            if is_room {
                                this.reload_room(cx);
                            } else {
                                this.reload_detail(cx);
                            }
                        }
                    }
                }
            });
        }).detach();
    }

    /// 桌面端启动静默检查一次应用更新，并每 60 分钟复查一次（main.ts:3194-3195，G-002）。
    fn start_silent_update_checks(&mut self, cx: &mut Context<Self>) {
        if self.update_timer_started {
            return;
        }
        self.update_timer_started = true;
        cx.spawn(async move |this, cx| {
            loop {
                let task = this.update(cx, |_, cx| invoke::<Option<AppUpdate>>(cx, "check_app_update", json!({})));
                if let Ok(task) = task {
                    if let Ok(found) = task.await {
                        let _ = this.update(cx, |this, cx| {
                            this.services.app_update = found;
                            cx.notify();
                        });
                    }
                }
                cx.background_executor().timer(Duration::from_secs(60 * 60)).await;
            }
        }).detach();
    }

    fn adopt_cli_handoffs(&mut self, list: Vec<CliHandoffItem>, cx: &mut Context<Self>) {
        self.cli_handoffs = list
            .into_iter()
            .map(|item| (item.conversation_id, snapshot::base_agent(&item.agent_id).to_string()))
            .collect();
        cx.notify();
    }

    fn handle_cli_returned(&mut self, ev: CliReturnedEvent, cx: &mut Context<Self>) {
        let base = snapshot::base_agent(&ev.agent_id).to_string();
        self.cli_handoffs.remove(&(ev.conversation_id.clone(), base));
        let who = self.member_name(&ev.agent_id);
        let msg = if ev.imported > 0 {
            format!("{who} 的 CLI 已关闭，会话回到同席，已补上 CLI 里的 {} 条对话", ev.imported)
        } else {
            format!("{who} 的 CLI 已关闭，会话回到同席")
        };
        self.toast(msg, false, cx);
        self.refresh_list_via_window(false, cx);
        if self.selected.as_deref() == Some(ev.conversation_id.as_str()) {
            self.reload_detail(cx);
        }
        if self.room.as_ref().is_some_and(|r| r.chat == ev.conversation_id) {
            self.reload_room(cx);
        }
        cx.notify();
    }

    /// 供无 `&mut Window` 的事件回调安全刷新侧栏列表。
    fn refresh_list_via_window(&self, initial: bool, cx: &mut Context<Self>) {
        let win = self.main_window;
        cx.spawn(async move |_, cx| {
            let _ = win.update(cx, |root, window, cx| {
                if let Ok(hub) = root.downcast::<Hub>() {
                    hub.update(cx, |this, cx| this.refresh_list(initial, window, cx));
                }
            });
        }).detach();
    }

    /// 供无 `&mut Window` 的事件回调在服务页刷新 `service_inventory`。
    fn refresh_service_inventory_bg(&self, cx: &mut Context<Self>) {
        let task = invoke::<Vec<ServiceInfo>>(cx, "service_inventory", json!({}));
        cx.spawn(async move |this, cx| {
            if let Ok(items) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.services.inventory = items.into_iter().map(|s| (s.id.clone(), s)).collect();
                    cx.notify();
                });
            }
        }).detach();
    }

    /// 重新取会话列表；传真实搜索词、加并发世代防乱序，项目群顺带取成员会话和协作问答数（G-009）。
    pub fn refresh_list(&mut self, initial: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.list_generation = self.list_generation.wrapping_add(1);
        let generation = self.list_generation;
        let query = self.search.read(cx).value().trim().to_string();
        let list = invoke::<Vec<Conversation>>(
            cx,
            "list_conversations",
            json!({ "search": query, "archived": self.archived_filter }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let conversations = match list.await { Ok(c) => c, Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); return; } };
            let still_latest = this.update(cx, |this, _| should_apply_generation(this.list_generation, generation)).unwrap_or(false);
            if !still_latest { return; }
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
                if !should_apply_generation(this.list_generation, generation) {
                    return;
                }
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

    /// main.ts 的 selectConversation：取详情、并发世代校验、不强展子栏（G-033）、切会话滚入侧栏视野（G-036）与「会话不存在」兜底（G-004）。
    pub fn select_conversation(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.blur_search_if_focused(window, cx);
        if self.member_panel.open && self.member_panel.conversation_id != id {
            self.close_member_panel(cx);
        }
        let changed_conv = self.selected.as_deref() != Some(id.as_str());
        self.switching = Some(Instant::now());
        self.screen = Screen::Chat;
        self.selected = Some(id.clone());
        prefs::set("hub.selected", &id);
        if changed_conv {
            // 立即丢弃旧会话的视图缓存，避免新会话异步返回前的那一帧残留原会话画面。
            self.detail = None;
            self.room = None;
            self.chat = None;
            self.team = None;
            // 同步先定好当前群已知的模块（对齐 main.ts:898-901），避免切群首帧沿用上一群的 self.module 导致滑块跳两下。
            if let Some(rooms) = self.rooms_by_group.get(&id).filter(|r| !r.is_empty()) {
                let saved = prefs::get(&format!("hub.project-module.{id}")).unwrap_or_else(|| "team".into());
                let valid = matches!(saved.as_str(), "team" | "inquiries" | "brain-jobs")
                    || rooms.iter().any(|r| r.agent_id == saved);
                self.module = Some(if valid { saved } else { "team".into() });
            } else {
                self.module = None;
            }
            if let Some(ix) = self.conversations.iter().position(|c| c.id == id) {
                let handle = self.sidebar_scroll.clone();
                window.on_next_frame(move |_, _| handle.scroll_to_item(ix));
            }
        }
        self.detail_generation = self.detail_generation.wrapping_add(1);
        let generation = self.detail_generation;
        let task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": id }));
        cx.spawn_in(window, async move |this, cx| {
            let detail = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !should_apply_generation(this.detail_generation, generation) {
                    return;
                }
                match detail {
                    Err(e) => {
                        this.toast(e.clone(), true, cx);
                        if e.contains("会话不存在") {
                            prefs::remove("hub.selected");
                            this.selected = None;
                            this.detail = None;
                            this.room = None;
                            this.chat = None;
                            this.team = None;
                            this.refresh_list(true, window, cx);
                        }
                    }
                    Ok(detail) if this.selected.as_deref() == Some(&detail.conversation.id) => {
                        let group = detail.conversation.id.clone();
                        let project = detail.project.is_some();
                        if project {
                            this.rooms_by_group.insert(group.clone(), detail.project_agent_chats.clone());
                            let saved = prefs::get(&format!("hub.project-module.{group}")).unwrap_or_else(|| "team".into());
                            let valid = matches!(saved.as_str(), "team" | "inquiries" | "brain-jobs") || detail.project_agent_chats.iter().any(|c| c.agent_id == saved);
                            this.module = Some(if valid { saved } else { "team".into() });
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
                }
            });
        }).detach();
    }

    /// main.ts 的 selectProjectModule：团队对话 / 协作问答 / Leader 任务 / 某个成员会话。
    pub fn select_module(&mut self, group: String, module: String, window: &mut Window, cx: &mut Context<Self>) {
        self.blur_search_if_focused(window, cx);
        prefs::set(&format!("hub.project-module.{group}"), &module);
        if self.selected.as_deref() != Some(&group) || self.screen != Screen::Chat { return self.select_conversation(group, window, cx); }
        self.switching = Some(Instant::now());
        self.module = Some(module.clone());
        self.set_sidebar_expanded(Some(group.clone()));
        self.team = None;
        self.chat = None;
        if matches!(module.as_str(), "team" | "inquiries" | "brain-jobs") {
            self.room = None;
            if module == "inquiries" { self.refresh_inquiries(group, cx); }
            else if module == "brain-jobs" { self.refresh_brain_jobs(group, cx); }
            self.page_ready();
        } else {
            if self.room.as_ref().is_some_and(|r| r.group != group || r.agent != module) {
                self.room = None;
            }
            self.open_room(group, module, window, cx);
        }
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
        let h = hub.clone();
        transport::listen(cx, "cli-handoffs", move |payload, cx| {
            if let Ok(list) = serde_json::from_value::<Vec<CliHandoffItem>>(payload.clone()) {
                let _ = h.update(cx, |this, cx| this.adopt_cli_handoffs(list, cx));
            }
        });
        let h = hub.clone();
        transport::listen(cx, "cli-returned", move |payload, cx| {
            if let Ok(ev) = serde_json::from_value::<CliReturnedEvent>(payload.clone()) {
                let _ = h.update(cx, |this, cx| this.handle_cli_returned(ev, cx));
            }
        });
        // 群聊讨论进度：按 revision 防乱序，结束时刷新侧栏列表并重取当前会话（G-004）。
        let h = hub.clone();
        transport::listen(cx, "discussion-state", move |payload, cx| {
            let Ok(event) = serde_json::from_value::<types::DiscussionEvent>(payload.clone()) else { return };
            let _ = h.update(cx, |this, cx| {
                if event.revision < this.discussion_revision {
                    return;
                }
                this.discussion_revision = event.revision;
                let ended = !dialogs::discussion_busy(Some(&event.discussion));
                this.adopt_discussion(event.discussion, cx);
                if ended {
                    this.refresh_list_via_window(false, cx);
                }
            });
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

    /// 启动初始快照写入（种下已完成运行记录，避免把历史失败当成新完成弹 toast）。
    fn seed_runtime_snapshot(&mut self, agent: &str, snapshot: RuntimeSnapshot) {
        let runs: Vec<&RunSnapshot> = snapshot.active.iter().chain(snapshot.runs.iter()).collect();
        for run in runs {
            if !data::entry_busy(&run.record.status) {
                self.last_final_runs.insert(
                    format!("{agent}:{}", run.record.conversation_id),
                    format!("{}:{}", run.record.id, run.record.status),
                );
            }
        }
        self.last_final_seeded.insert(agent.to_string());
        self.runtimes.insert(agent.to_string(), snapshot);
    }

    /// 某成员的运行状态变了：防 revision 倒退、同步服务页/成员会话/主会话列表，并弹出运行错误 toast（main.ts onState，G-004）。
    pub fn adopt_runtime(&mut self, agent: &str, snapshot: RuntimeSnapshot, cx: &mut Context<Self>) {
        if self.runtimes.get(agent).is_some_and(|old| snapshot.revision < old.revision) {
            return;
        }
        let old = self.runtimes.insert(agent.to_string(), snapshot);
        let Some(current) = self.runtimes.get(agent).cloned() else { return };

        if self.screen == Screen::Services && old.as_ref().is_some_and(|o| o.connection != current.connection) {
            self.refresh_service_inventory_bg(cx);
        }

        if let Some(room) = &self.room {
            if snapshot::base_agent(&room.agent) == agent {
                let chat = room.chat.clone();
                let was = data::busy_in(old.as_ref(), &chat);
                let now = data::busy_in(Some(&current), &chat);
                let entries = Rc::new(data::timeline(&room.agent, &room.detail, Some(&current)));
                self.set_entries(entries, cx);
                if was && !now { self.reload_room(cx); }
            }
        }

        let runs: Vec<&RunSnapshot> = current.active.iter().chain(current.runs.iter()).collect();
        let mut need_list_refresh = false;
        let mut reload_selected = false;
        let mut reload_room = false;
        let mut errors_to_toast = Vec::new();
        for active in runs {
            let conv_id = &active.record.conversation_id;
            let is_live = data::entry_busy(&active.record.status);
            if self.room.as_ref().is_some_and(|r| r.chat == *conv_id) {
                let completed: Vec<String> = active
                    .tool_events
                    .iter()
                    .filter(|t| t.status != "running")
                    .map(|t| format!("{}:{}:{}", t.event_id, t.status, t.output.as_ref().map_or(0, String::len)))
                    .collect();
                let stamp = format!("{}:{}:{}", active.record.id, active.record.status, completed.join("|"));
                if (!completed.is_empty() || !is_live) && self.project_chat_refresh_stamp.get(conv_id) != Some(&stamp) {
                    self.project_chat_refresh_stamp.insert(conv_id.clone(), stamp);
                    reload_room = true;
                }
            }
            let key = format!("{agent}:{conv_id}");
            let final_stamp = format!("{}:{}", active.record.id, active.record.status);
            if !is_live && self.last_final_runs.get(&key) != Some(&final_stamp) {
                let first = !self.last_final_runs.contains_key(&key) && !self.last_final_seeded.contains(agent);
                self.last_final_runs.insert(key, final_stamp);
                if first {
                    continue;
                }
                need_list_refresh = true;
                if self.screen == Screen::Chat && self.selected.as_deref() == Some(conv_id.as_str()) {
                    reload_selected = true;
                }
                if let Some(err) = active.record.error.as_deref().filter(|s| !s.is_empty()) {
                    errors_to_toast.push(err.to_string());
                }
            }
        }
        self.last_final_seeded.insert(agent.to_string());

        if reload_room {
            self.reload_room(cx);
        }
        if need_list_refresh {
            self.refresh_list_via_window(false, cx);
        }
        if reload_selected {
            self.reload_detail(cx);
        }
        for err in errors_to_toast {
            self.toast(err, true, cx);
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
            let mut focus = 30.0f32;
            let mut pastel = false;
            if let (Some(image), Some(list)) = (image, list) {
                if let (Ok(url), Ok(list)) = (image.await, list.await) {
                    use base64::Engine;
                    picture = url.split_once(',').and_then(|(_, b)| base64::engine::general_purpose::STANDARD.decode(b).ok()).and_then(|b| image::load_from_memory(&b).ok()).map(|i| i.to_rgba8());
                    if let Some(bg) = list.iter().find(|b| Some(&b.id) == custom.as_ref()) {
                        if bg.mode == "figure" { mode = Mode::Figure; }
                        if let Some(f) = bg.focus { focus = (f as f32).clamp(0.0, 100.0); }
                    }
                }
            }
            if picture.is_none() {
                let builtin = if custom.is_some() { "chenwu".to_string() } else { saved.id };
                pastel = builtin != "plain";
                picture = theme_picker::builtin_picture(&builtin);
            }
            let _ = this.update(cx, |this, cx| {
                // 按钮色 hsl(h 34% 64%)，取自背景图（accent.ts）；450ms 平滑过渡（G-026）。
                let h = picture.as_ref().map(backdrop::hue).unwrap_or(248.0) / 360.0;
                let target_btn = hsla(h, 0.34, 0.64, 1.0);
                this.set_target_btn(target_btn, Instant::now());
                this.theme_focus = focus;
                this.theme_pastel = pastel;
                (this.picture, this.mode, this.backdrop) = (picture, mode, None);
                cx.notify();
            });
        }).detach();
    }

    /// 侧栏和主区贴满窗口，背景连同两块的磨砂一起合成一张图；窗口尺寸、缩放或 theme 版本变了走 80ms 去抖异步合成（0ms 阻塞，G-056）。
    fn ensure_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Arc<RenderImage> {
        let key = (window.viewport_size(), window.scale_factor(), self.backdrop_version);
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
                let (vp, scale, _) = key;
                let (w, h) = (f32::from(vp.width), f32::from(vp.height));
                let bgra = backdrop::compose_flat_bgra(self.picture.as_ref(), &self.mode, &self.veil, w, h, sidebar::width(w), scale);
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
                // 换主题走这里：旧的整窗贴图不手动放掉会一直留在 GPU 图集里，换一次留一张。
                if let Some((_, old)) = self.backdrop.replace((key, img.clone())) {
                    let _ = window.drop_image(old);
                }
                log(format!("backdrop {}x{} scale {scale} 同步合成 {:.1}ms", (w * scale) as u32, (h * scale) as u32, t.elapsed().as_secs_f32() * 1000.0));
                img
            }
        }
    }

    fn schedule_backdrop_compose(&mut self, key: (Size<Pixels>, f32, u64), window: &mut Window, cx: &mut Context<Self>) {
        self.backdrop_seq = self.backdrop_seq.wrapping_add(1);
        self.backdrop_pending = Some(key);
        let seq = self.backdrop_seq;
        let (vp, scale, _) = key;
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

    fn has_modal_open(&self) -> bool {
        self.theme_picker.modal_open
            || self.services.app_update_modal.is_some()
            || self.services.companion_modal.is_some()
            || self.services.install_confirm_agent.is_some()
            || self.services.open_avatar_target.is_some()
            || self.native_sessions.modal.is_some()
            || self.dialogs.active.is_some()
            || self.chat_overlay.has_modal()
    }

    /// 弹窗打开时按需合成并缓存重度模糊整窗遮罩图；滑条拖动期间走 80ms 异步防抖，日常无弹窗 0 开销（R4-A-3）。
    fn ensure_modal_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if !self.has_modal_open() {
            return None;
        }
        let key = (window.viewport_size(), window.scale_factor(), self.backdrop_version);
        let cached_key = self.modal_backdrop.as_ref().map(|(k, _)| *k);
        match decide_backdrop_action(cached_key, self.modal_backdrop_pending, key) {
            BackdropAction::Hit => self.modal_backdrop.as_ref().map(|(_, img)| img.clone()),
            BackdropAction::UseStaleAndSchedule { schedule } => {
                if schedule {
                    self.schedule_modal_backdrop_compose(key, window, cx);
                }
                self.modal_backdrop.as_ref().map(|(_, img)| img.clone())
            }
            BackdropAction::ComposeSync => {
                self.modal_backdrop_seq = self.modal_backdrop_seq.wrapping_add(1);
                self.modal_backdrop_pending = None;
                let (vp, scale, _) = key;
                let (w, h) = (f32::from(vp.width), f32::from(vp.height));
                let bgra = backdrop::compose_modal_flat_bgra(self.picture.as_ref(), &self.mode, &self.veil, w, h, sidebar::width(w), scale);
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
                // 换主题弹窗里每点一个主题都走这里，旧遮罩不放掉会在 GPU 图集里一张张攒下来。
                if let Some((_, old)) = self.modal_backdrop.replace((key, img.clone())) {
                    let _ = window.drop_image(old);
                }
                Some(img)
            }
        }
    }

    fn schedule_modal_backdrop_compose(&mut self, key: (Size<Pixels>, f32, u64), window: &mut Window, cx: &mut Context<Self>) {
        self.modal_backdrop_seq = self.modal_backdrop_seq.wrapping_add(1);
        self.modal_backdrop_pending = Some(key);
        let seq = self.modal_backdrop_seq;
        let (vp, scale, _) = key;
        let (w, h) = (f32::from(vp.width), f32::from(vp.height));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(BACKDROP_DEBOUNCE_MS)).await;
            let Ok(Some((picture, mode, veil))) = this.update(cx, |this, _| {
                (this.modal_backdrop_seq == seq && this.modal_backdrop.is_some())
                    .then(|| (this.picture.clone(), this.mode, this.veil))
            }) else {
                return;
            };
            let bgra = cx
                .background_executor()
                .spawn(async move {
                    backdrop::compose_modal_flat_bgra(picture.as_ref(), &mode, &veil, w, h, sidebar::width(w), scale)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.modal_backdrop_seq != seq || this.modal_backdrop.is_none() {
                    return;
                }
                if let Some((_, old)) = this.modal_backdrop.take() {
                    let _ = window.drop_image(old);
                }
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
                this.modal_backdrop = Some((key, img));
                this.modal_backdrop_pending = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// 只剩呼吸点、流光、转圈这类慢循环时按 30 帧重画：整窗重画一帧约 3ms CPU，跟着 120Hz 以上的刷新率满跑，
    /// 光一个呼吸点就白吃三成多单核。真过渡（悬停、展开、换页、换主题色）照旧 `request_animation_frame` 满帧。
    pub fn pulse_frame(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.pulse_frame_pending, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(33)).await;
            let _ = this.update(cx, |this, cx| {
                this.pulse_frame_pending = false;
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
    pub(crate) fn set_sidebar_expanded(&mut self, next: Option<String>) {
        if self.expanded == next {
            return;
        }
        let now = Instant::now();
        if let Some(prev) = self.expanded.as_deref() {
            self.motion.disclosures.toggle_static(&format!("sidebar-subnav-{prev}"), false, now);
        }
        if let Some(curr) = next.as_deref() {
            self.motion.disclosures.toggle_static(&format!("sidebar-subnav-{curr}"), true, now);
        }
        self.expanded = next;
    }

    pub(crate) fn current_view_key(&self) -> String {
        match self.screen {
            Screen::Services => "services".to_string(),
            Screen::Chat => format!(
                "chat:{}:{}",
                self.selected.as_deref().unwrap_or(""),
                self.module.as_deref().unwrap_or("")
            ),
        }
    }

    /// 当前路由对应的数据是否已就绪（避免切会话异步返回前的过渡帧提前消耗换页动效或残留旧会话）。
    fn active_view_ready(&self) -> bool {
        if self.boot_error.is_some() || !self.booted {
            return false;
        }
        match self.screen {
            Screen::Services => true,
            Screen::Chat => {
                let Some(detail) = self.detail.as_ref() else { return false; };
                if self.selected.as_deref() != Some(detail.conversation.id.as_str()) {
                    return false;
                }
                if detail.project.is_some() {
                    match self.module.as_deref() {
                        Some("team" | "inquiries" | "brain-jobs") => true,
                        Some(m) => self.room.as_ref().is_some_and(|r| r.group == detail.conversation.id && r.agent == m),
                        None => false,
                    }
                } else {
                    true
                }
            }
        }
    }

    /// 思考 / 工具块展开收起动画期间：每帧重测对应行高，并在必要时解除 tail 吸底，保证点击行纹丝不动。
    fn sync_disclosure_animations(&mut self, view_key: &str, now: Instant, cx: &mut Context<Self>) {
        let rows = self.motion.disclosures.take_remeasure_rows(view_key, now);
        if rows.is_empty() {
            return;
        }
        let top = self.scroller.read(cx).logical_scroll_top();
        self.scroller.update(cx, |s, cx| {
            if s.is_following_tail() && top.item_ix < s.item_count() {
                s.scroll_to_offset(top, cx);
            }
            let n = s.item_count();
            for ix in rows {
                if ix < n {
                    s.remeasure_items(ix..ix + 1, cx);
                }
            }
        });
    }
}

impl Render for Hub {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.motion.sync(now);
        self.tick_btn_transition(now);
        let view_ready = self.active_view_ready();
        let view_key = self.current_view_key();
        text::sync_view_key(window, &view_key, cx);
        if view_ready {
            self.motion.view.trigger(&view_key, now);
        }
        self.sync_disclosure_animations(&view_key, now, cx);

        let bg = self.ensure_backdrop(window, cx);
        let modal_bg = self.ensure_modal_backdrop(window, cx);
        ui::set_modal_backdrop(modal_bg);
        if !self.first_frame {
            self.first_frame = true;
            let started = self.started;
            log(format!("首次 render 开始 {:.1}ms（{}）", started.elapsed().as_secs_f32() * 1000.0, transport::describe(cx)));
            window.on_next_frame(move |_, _| log(format!("首帧画完（下一帧开始）{:.1}ms epoch {}", started.elapsed().as_secs_f32() * 1000.0, epoch_ms())));
            self.start_tests(window, cx);
        }
        if view_ready {
            if let Some(t) = self.switching.take() {
                let n = self.room.as_ref().map_or(0, |r| r.entries.len());
                window.on_next_frame(move |_, _| log(format!("切换 {n} 条：到下一帧 {:.1}ms", t.elapsed().as_secs_f32() * 1000.0)));
            }
        }
        self.tick_autoscroll(window, cx);

        let vp = window.viewport_size();
        let side_w = sidebar::width(f32::from(vp.width));
        let maximized = window.is_maximized();
        let window_button = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .size(px(32.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                // □ × 用 Noto Sans SC 会是全角大方块；Chromium 实际落到了 Segoe UI 上，这里也指定它。
                .font_family("Segoe UI")
                .text_size(px(15.))
                .text_color(rgb(0x666d8c))
                .hover(|d| d.bg(rgba(0xffffffbf)))
                .child(glyph)
        };
        let main_el = self.main_area(window, cx);
        let main_wrapped = self.motion.apply_view_enter(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(main_el)
                .when_some(self.motion.view_veil(rgba(0xf6f5fcff).into()), |d, veil| d.child(veil)),
        );
        let overlays = self.render_all_overlays(window, cx);
        let toast = self.toast.clone();
        let toast_el = toast.map(|(text, error, _)| {
            let card = div()
                .max_w(px(560.))
                .px(px(16.))
                .py(px(9.))
                .rounded(px(12.))
                .border_1()
                .when(error, |d| {
                    d.bg(rgba(0xfff3f0eb))
                        .border_color(rgb(0xecd7d2))
                        .text_color(rgb(0xb0634f))
                })
                .when(!error, |d| {
                    d.bg(rgba(0xfbfbffeb))
                        .border_color(rgba(0xffffffeb))
                        .text_color(rgba(INK))
                })
                .shadow(vec![BoxShadow {
                    color: rgba(0x464a8233).into(),
                    offset: point(px(0.), px(10.)),
                    blur_radius: crate::ui::css_blur(30.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .text_size(px(13.))
                .child(text);
            let card = self.motion.apply_toast_in("toast", card);
            div()
                .absolute()
                .bottom(px(25.))
                .left(px(side_w))
                .right_0()
                .flex()
                .justify_center()
                .child(card)
        });
        let hud_active = self.hud_active;

        let sidebar_el = self.sidebar(side_w, window, cx);
        let waiting_spinner = self.boot_error.is_none()
            && (!self.booted
                || (self.screen == Screen::Chat && self.detail.is_none())
                || (self.screen == Screen::Chat
                    && self.detail.as_ref().is_some_and(|d| d.project.is_some())
                    && !matches!(self.module.as_deref(), Some("team" | "inquiries" | "brain-jobs"))
                    && self.room.is_none()));
        let live_pulse = waiting_spinner
            || self.runtimes.values().any(|rt| {
                rt.connection == "connecting"
                    || rt.active.as_ref().is_some_and(|r| data::entry_busy(&r.record.status))
                    || rt.runs.iter().any(|r| data::entry_busy(&r.record.status))
            })
            || dialogs::discussion_busy(self.discussions_latest.as_ref());
        if self.motion.advance(now) || self.btn_anim_start.is_some() {
            window.request_animation_frame();
        } else if live_pulse {
            self.pulse_frame(cx);
        }

        div()
            .id("hub-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .font_family(SANS)
            .text_size(px(14.))
            .text_color(rgba(INK))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                if std::mem::take(&mut this.search_box_pressed) {
                    return;
                }
                this.blur_search_if_focused(window, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if this.chat_overlay.msg_menu().is_none() && this.dialogs.context_menu.is_none() {
                    let sel = text::selected_text(window, cx);
                    if !sel.is_empty() {
                        this.open_selection_menu(sel, ev.position, cx);
                    }
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.handle_global_key_down(ev, window, cx)))
            .child(text::SelectionLayer::new(self.focus_handle.clone()))
            .child(img(bg).absolute().top_0().left_0().w(vp.width).h(vp.height).object_fit(ObjectFit::Fill))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .child(sidebar_el)
                    .child(main_wrapped),
            )
            // 窗口按钮：和会话头同一行、贴主区右上角（HUD、最小化到托盘、最大化/还原、退出）。
            .child(
                div()
                    .absolute()
                    .top(px(18.))
                    .right(px(12.))
                    .flex()
                    .gap(px(2.))
                    .child(
                        window_button("hud", "▣")
                            .when(hud_active, |d| d.text_color(rgba(ui::ACCENT2)))
                            .tooltip(ui::hover_tip("HUD 模式"))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_hud(cx))),
                    )
                    .child(
                        window_button("min", "−")
                            .tooltip(ui::hover_tip("最小化到托盘"))
                            .on_click(|_, window, cx| {
                                if let Some(host) = cx.try_global::<InProcessHost>() {
                                    if tray::should_enable_tray_and_hotkey(true) {
                                        host.shell.hide_main_window();
                                        // 收进托盘释放界面内存（用户要的，唤回慢一两秒也行）：等最后一帧画完，
                                        // 主窗口还藏着、HUD 也没开，才把工作集还给系统。
                                        let shell = host.shell.clone();
                                        cx.spawn(async move |cx| {
                                            cx.background_executor().timer(Duration::from_secs(2)).await;
                                            let hud_open = cx.update(|cx| hud::is_hud_open(cx));
                                            if !hud_open && !shell.main_window_visible() {
                                                gpui_shell::trim_working_set();
                                            }
                                        })
                                        .detach();
                                        return;
                                    }
                                }
                                window.minimize_window();
                            }),
                    )
                    .child(
                        window_button("max", if maximized { "❐" } else { "□" })
                            .tooltip(ui::hover_tip(if maximized { "还原窗口" } else { "最大化" }))
                            .on_click(|_, window, _| window.zoom_window()),
                    )
                    .child(
                        div()
                            .id("close")
                            .size(px(32.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .font_family("Segoe UI")
                            .text_size(px(15.))
                            .text_color(rgb(0x666d8c))
                            .hover(|d| d.bg(rgb(0xd0656b)).text_color(white()))
                            .tooltip(ui::hover_tip("退出同席"))
                            .child("×")
                            .on_click(|_, _, cx| {
                                if let Some(host) = cx.try_global::<InProcessHost>() {
                                    host.core.request_quit();
                                } else {
                                    cx.quit();
                                }
                            }),
                    ),
            )
            .children(overlays)
            // 提示条（#toast）：主区底部居中，错误态淡红底淡红边。
            .children(toast_el)
    }
}

impl Hub {
    /// 主区按路由出页（main.ts 的 renderChat / renderServices）。
    fn main_area(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let narrow = f32::from(window.viewport_size().width) <= 980.0;
        let spin_01 = self.motion.dash_offset(1.15, 1.0);
        if let Some(e) = &self.boot_error {
            let err = ui::relabel(e, &self.leader);
            return pages::error_page_with_retry(
                "本地工作空间未能打开。",
                err,
                self.btn,
                cx.listener(|this, _, window, cx| this.boot(window, cx)),
            )
            .into_any_element();
        }
        if !self.booted {
            return pages::wait_page("正在打开你的工作空间…".into(), spin_01).into_any_element();
        }
        if self.screen == Screen::Services {
            return pages::services(self, narrow, window, cx).into_any_element();
        }
        let Some(detail) = &self.detail else {
            // 切会话期间本地读取仅需数毫秒：留干净空白过渡，不闪加载菊花也不残留旧会话。
            if self.switching.is_some() {
                return div().flex_1().into_any_element();
            }
            return pages::wait_page("正在打开…".into(), spin_01).into_any_element();
        };
        if self.selected.as_deref() != Some(detail.conversation.id.as_str()) {
            return div().flex_1().into_any_element();
        }
        if detail.project.is_some() {
            match self.module.as_deref() {
                Some("team") => return pages::team(self, narrow, window, cx).into_any_element(),
                Some("inquiries") => return pages::inquiries(self, narrow, window, cx).into_any_element(),
                Some("brain-jobs") => return pages::brain_jobs(self, narrow, window, cx).into_any_element(),
                Some(m) if self.room.as_ref().is_some_and(|r| r.group == detail.conversation.id && r.agent == m) => {
                    return self.room_page(narrow, window, cx).into_any_element();
                }
                _ => {
                    if self.switching.is_some() {
                        return div().flex_1().into_any_element();
                    }
                    return pages::wait_page("正在载入会话…".into(), spin_01).into_any_element();
                }
            }
        }
        pages::chat(self, narrow, window, cx).into_any_element()
    }

    /// 全局键盘分发：`Ctrl+C` 复制页面文字选区，`Ctrl+K` 聚焦搜索框，`Escape` 按优先级逐层取消/关闭/停回复（G-005）。
    fn handle_global_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &ev.keystroke.modifiers;
        if (mods.control || mods.platform) && !mods.alt && !mods.shift && ev.keystroke.key.eq_ignore_ascii_case("c") {
            if text::copy_selection(window, cx) {
                cx.stop_propagation();
                return;
            }
        }
        if mods.control && !mods.alt && !mods.shift && !mods.platform && ev.keystroke.key.eq_ignore_ascii_case("k") {
            self.search.update(cx, |s, cx| s.focus(window, cx));
            cx.stop_propagation();
            return;
        }
        if !ev.keystroke.key.eq_ignore_ascii_case("escape") {
            return;
        }
        let snap = self.escape_snapshot();
        match resolve_escape_action(snap) {
            EscAction::CancelInlineRename => {
                if self.renaming_conv.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if self.services.renaming_agent.take().is_some() {
                    self.services.rename_input = None;
                    self.services.rename_sub = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            EscAction::CloseTransientMenu => {
                self.close_context_menu(cx);
                self.chat_overlay.close_transient();
                self.services.open_menu_agent = None;
                self.services.open_avatar_target = None;
                self.services.hermes_dropdown_open = false;
                self.services.remote_reset_armed = false;
                self.brain_jobs.plan.history_open = false;
                if let Some(chat) = self.chat.as_mut() {
                    chat.model_open = false;
                    chat.discussion_open = false;
                }
                if let Some(draft) = self.member_panel.project_draft.as_mut() {
                    draft.open_dropdown = None;
                }
                close_modal_dropdowns(
                    self.dialogs.active.as_mut(),
                    self.services.companion_modal.as_mut(),
                );
                cx.stop_propagation();
                cx.notify();
            }
            EscAction::CloseModal => {
                if self.theme_picker.modal_open {
                    self.theme_picker.modal_open = false;
                    self.motion.close_overlay("theme-modal");
                } else if self.services.app_update_modal.take().is_some() {
                    self.motion.close_overlay("app-update-modal");
                } else if self.services.companion_modal.take().is_some() {
                    self.motion.close_overlay("companion-modal");
                } else if self.services.install_confirm_agent.take().is_some() {
                    self.motion.close_overlay("install-confirm-modal");
                } else if self.native_sessions.modal.is_some() {
                    self.close_native_sessions(cx);
                    self.motion.close_overlay("native-sessions-modal");
                } else if self.dialogs.active.is_some() {
                    self.close_dialog(cx);
                    self.motion.close_overlay("dialog-modal");
                } else if self.chat_overlay.close_modal() {
                }
                self.blur_search_if_focused(window, cx);
                cx.stop_propagation();
                cx.notify();
            }
            EscAction::CloseMemberPanel => {
                self.close_member_panel(cx);
                self.motion.close_overlay("member-panel");
                cx.stop_propagation();
            }
            EscAction::StopActiveReply => {
                if self.room.is_some() {
                    self.stop_room(cx);
                } else if self.chat.is_some() {
                    self.stop_chat(cx);
                }
                cx.stop_propagation();
            }
            EscAction::None => {
                if text::has_selection(window, cx) {
                    text::clear_selection(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if self.search.focus_handle(cx).is_focused(window) {
                    window.focus(&self.focus_handle, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }
        }
    }

    pub fn blur_search_if_focused(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn escape_snapshot(&self) -> EscapeSnapshot {
        let inline_renaming = self.renaming_conv.is_some() || self.services.renaming_agent.is_some();
        let transient_menu_open = self.dialogs.context_menu.is_some()
            || self.chat_overlay.transient_open()
            || self.services.open_menu_agent.is_some()
            || self.services.open_avatar_target.is_some()
            || self.services.hermes_dropdown_open
            || self.brain_jobs.plan.history_open
            || self.chat.as_ref().is_some_and(|c| c.model_open || c.discussion_open)
            || self.member_panel.project_draft.as_ref().is_some_and(|d| d.open_dropdown.is_some())
            || modal_dropdown_open(
                self.dialogs.active.as_ref(),
                self.services.companion_modal.as_ref(),
            );
        let modal_open = self.has_modal_open();
        let member_panel_open = self.member_panel.open;
        let active_reply_busy = if let Some(room) = &self.room {
            let rt = self.runtimes.get(snapshot::base_agent(&room.agent));
            data::busy_in(rt, &room.chat)
        } else if let (Some(detail), Some(chat)) = (&self.detail, &self.chat) {
            if detail.conversation.kind == "direct" {
                let agent = detail.conversation.members.first().map(String::as_str).unwrap_or("");
                let rt = self.runtimes.get(snapshot::base_agent(agent));
                data::busy_in(rt, &chat.conversation)
            } else {
                dialogs::discussion_busy(chat.discussion.as_ref())
            }
        } else {
            false
        };
        EscapeSnapshot {
            inline_renaming,
            transient_menu_open,
            modal_open,
            member_panel_open,
            active_reply_busy,
        }
    }

    // ---------- F-1 ~ F-5 统一入口与转发桩（签名固定，别单按 F0-接口.md 接入） ----------

    /// 全站统一手动连接成员入口：调 `connect_<key>`、记 `remember_pick(base, true)`、接管快照并报错弹 toast（G-057）。
    #[allow(dead_code)]
    pub fn connect_agent_unified(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let base = snapshot::base_agent(&agent_id).to_string();
        let key = harness_key(&base);
        services_page::remember_pick(&base, true);
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{key}"), json!({}));
        cx.spawn(async move |this, cx| match task.await {
            Ok(snap) => {
                let _ = this.update(cx, |this, cx| {
                    this.adopt_runtime(&base, snap, cx);
                    this.toast("原生接口已连接", false, cx);
                });
            }
            Err(e) => {
                let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
            }
        })
        .detach();
    }

    /// 切入服务页时统一刷新数据（供 `sidebar.rs` F-1 与其他入口调用，G-004）。
    #[allow(dead_code)]
    pub fn enter_services(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blur_search_if_focused(window, cx);
        self.screen = Screen::Services;
        self.refresh_services_data(window, cx);
        cx.notify();
    }

    /// 启动后后台扫描并静默接入本机成员 + 首次无成员引导（G-002）。
    pub fn auto_connect_on_boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auto_connect_on_boot_impl(window, cx);
    }

    /// 打开指定目标（`"user"` / `"agent:<id>"` / `"conversation:<id>"`）的换头像面板（G-023）。
    // F-5 实现：供 chat.rs / team.rs（F-2）与 services_page.rs（F-5）复用。
    #[allow(dead_code)]
    pub fn open_avatar_picker(&mut self, target: String, cx: &mut Context<Self>) {
        self.services.open_avatar_target = Some(target);
        cx.notify();
    }

    /// 拖放外部文件到聊天/成员/团队/HUD 输入区（G-013）。
    pub fn stage_external_paths_for_room(&mut self, room: String, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.stage_paths_for_room(room, paths, cx);
    }

    /// 拖放外部文件到协作问答输入框（G-013）。
    pub fn stage_external_paths_for_answer(
        &mut self,
        group: String,
        input: Entity<TextareaState>,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stage_paths_for_answer(group, paths, input, window, cx);
    }

    pub fn toggle_hud(&mut self, cx: &mut Context<Self>) {
        // 进程内主线程直接调 hud::toggle_hud，免经后台 invoke 往返（G-062）。
        if let Some(host) = cx.try_global::<InProcessHost>().cloned() {
            hud::toggle_hud(&host.core, &host.shell, cx);
            self.hud_active = hud::is_hud_open(cx);
            cx.notify();
            return;
        }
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

    /// HUD 浮窗的一帧。Tauri 的浮窗没有标题栏与会话切换（切换在主窗口做并广播 `hud:select`），
    /// 所以这里只带状态行、连接/忙碌、待发附件和消息。
    pub fn hud_snapshot(&self) -> hud::HudSnapshot {
        if let Some(room) = &self.room {
            let runtime = self.runtimes.get(snapshot::base_agent(&room.agent));
            let connected = runtime.is_some_and(|r| r.connection == "connected");
            let busy = data::busy_in(runtime, &room.chat);
            let name = self.member_name(&room.agent);
            // 放开 HUD 全量消息列表（不再硬截 12 条，G-012）。
            let messages = room.entries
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
                // HUD 就是主窗口那颗 composer（src/project_agent_view.ts:9 的 placeholder）。
                placeholder: format!("发消息给 {name}…"),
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
            // 放开 HUD 团队消息全量列表（G-012）。
            let messages = team.items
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
                // 项目群 → main.ts:2070 的 detail.project 分支。
                placeholder: "描述目标、讨论方案，或让项目组推进实现…".into(),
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
            // 放开 HUD 私聊/群聊消息全量列表（G-012）。
            let messages = chat.entries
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
                // main.ts:2070：归档 → 恢复提示，其余 → 常态提示。
                placeholder: if detail.conversation.archived {
                    "恢复会话后，可以继续记录。".into()
                } else {
                    "写下你的需求、问题，或今天的想法…".into()
                },
            };
        }

        hud::HudSnapshot {
            status_line: self
                .boot_error
                .clone()
                .unwrap_or_else(|| "同席工作空间已就绪（暂无打开的会话）".into()),
            connected: false,
            busy: false,
            attachment_room: None,
            pending_attachments: Vec::new(),
            messages: Vec::new(),
            placeholder: "写下你的需求、问题，或今天的想法…".into(),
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
        prefs::init(directory.clone());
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
        // 滑条照网页 theme.css：`scrollbar-width: thin`、rgb(150 146 196 / .4)，悬停 .55。组件库默认是 6px（悬停 8px）的灰条，太粗。
        {
            let base = gpui_kit::base::Theme::global_mut(cx);
            let (thumb, hover): (Hsla, Hsla) = (rgba(0x9692c466).into(), rgba(0x9692c48c).into());
            let styles = base
                .scrollbar
                .styles()
                .clone()
                .thumb(|s| s.bg(thumb).width(px(4.)).radius(px(2.)))
                .thumb_hover(|s| s.bg(hover).width(px(5.)).radius(px(2.5)))
                .thumb_active(|s| s.bg(hover).width(px(5.)).radius(px(2.5)));
            base.scrollbar = gpui_kit::base::ScrollbarTheme::new()
                .with_mode(base.scrollbar.mode())
                .with_motion(base.scrollbar.motion())
                .with_styles(styles);
        }
        // 默认尺寸对齐 tauri.conf.json（1260×850，最小 920×640，标题「同席 · Agent Hub」），并按主屏尺寸合理夹取（G-029）。
        let (default_w, default_h) = cx
            .primary_display()
            .map(|d| {
                let db = d.bounds();
                let max_w = (f32::from(db.size.width) - 40.0).max(920.0);
                let max_h = (f32::from(db.size.height) - 80.0).max(640.0);
                (1260.0f32.min(max_w), 850.0f32.min(max_h))
            })
            .unwrap_or((1260.0, 850.0));
        let bounds = Bounds::centered(None, size(px(default_w), px(default_h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(920.), px(640.))),
            // 不要系统标题栏：同席自己画窗口按钮，顶部（logo 一块、会话头弹性空白区）拖动窗口。
            titlebar: Some(TitlebarOptions {
                title: Some("同席 · Agent Hub".into()),
                appears_transparent: true,
                ..Default::default()
            }),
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
    use super::{
        close_modal_dropdowns, decide_backdrop_action, modal_dropdown_open, parse_args,
        resolve_escape_action, should_apply_generation, BackdropAction, EscAction, EscapeSnapshot,
    };
    use crate::dialogs;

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
    fn search_and_detail_generation_guards_drop_stale_responses() {
        assert!(should_apply_generation(5, 5));
        assert!(!should_apply_generation(5, 4));
        assert!(!should_apply_generation(1, 0));
    }

    #[test]
    fn escape_priority_hierarchy_orders_rename_menu_modal_panel_stop() {
        // 全开时最优先退出行内改名
        let all = EscapeSnapshot {
            inline_renaming: true,
            transient_menu_open: true,
            modal_open: true,
            member_panel_open: true,
            active_reply_busy: true,
        };
        assert_eq!(resolve_escape_action(all), EscAction::CancelInlineRename);

        let menu = EscapeSnapshot { inline_renaming: false, ..all };
        assert_eq!(resolve_escape_action(menu), EscAction::CloseTransientMenu);

        let modal = EscapeSnapshot { transient_menu_open: false, ..menu };
        assert_eq!(resolve_escape_action(modal), EscAction::CloseModal);

        let panel = EscapeSnapshot { modal_open: false, ..modal };
        assert_eq!(resolve_escape_action(panel), EscAction::CloseMemberPanel);

        let stop = EscapeSnapshot { member_panel_open: false, ..panel };
        assert_eq!(resolve_escape_action(stop), EscAction::StopActiveReply);

        assert_eq!(resolve_escape_action(EscapeSnapshot::default()), EscAction::None);
    }

    #[test]
    fn modal_dropdown_esc_closes_dropdown_before_modal() {
        let mut group_dialog = Some(dialogs::ActiveDialog::GroupDiscussion(dialogs::GroupDiscussionModal {
            conversation_id: "c1".into(),
            members: vec![],
            participants: std::collections::HashSet::new(),
            rounds: 2,
            rounds_open: true,
            discussion: None,
            connecting: false,
            busy: false,
            error: String::new(),
        }));
        let snap = EscapeSnapshot {
            inline_renaming: false,
            transient_menu_open: modal_dropdown_open(group_dialog.as_ref(), None),
            modal_open: group_dialog.is_some(),
            member_panel_open: false,
            active_reply_busy: true,
        };
        assert_eq!(resolve_escape_action(snap), EscAction::CloseTransientMenu);
        close_modal_dropdowns(group_dialog.as_mut(), None);
        assert!(!modal_dropdown_open(group_dialog.as_ref(), None));
        assert!(group_dialog.is_some(), "关闭下拉时不得顺手关掉整个弹窗");

        let mut model_dialog = Some(dialogs::ActiveDialog::SessionModel(dialogs::SessionModelModal {
            conversation_id: "c2".into(),
            members: vec![],
            archived: false,
            agent_id: "a1".into(),
            provider: String::new(),
            model: String::new(),
            effort: String::new(),
            open_dropdown: Some("model".into()),
            connecting: false,
            busy: false,
            error: String::new(),
        }));
        assert!(modal_dropdown_open(model_dialog.as_ref(), None));
        close_modal_dropdowns(model_dialog.as_mut(), None);
        assert!(!modal_dropdown_open(model_dialog.as_ref(), None));
        assert!(model_dialog.is_some());
    }

    #[test]
    fn drag_areas_never_wrap_header_heading_actions_or_sidebar_buttons() {
        let ui_src = include_str!("ui.rs");
        let page_header_src = ui_src
            .split("pub fn page_header(")
            .nth(1)
            .unwrap()
            .split("pub fn title_block(")
            .next()
            .unwrap();
        // 外层 chat-header 和 heading 均不得挂 Drag，只有中间弹性空白 chat-header-drag 挂 Drag（G-032）。
        let before_drag = page_header_src.split("chat-header-drag").next().unwrap();
        assert!(!before_drag.contains("WindowControlArea::Drag"), "outer header and heading must not carry Drag");
        assert!(before_drag.contains(".child(heading)"), "heading must sit outside chat-header-drag");
        let after_drag = page_header_src.split("WindowControlArea::Drag").nth(1).unwrap();
        assert!(after_drag.contains(".child(actions)"));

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
