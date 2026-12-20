//! 私聊 / 群聊页：main.ts 的 renderConversationChat（聊天记录组装是 agentTimeline 的多成员版本），
//! 页头、消息列表、输入区、模型 / 思考强度与群聊讨论设置、发送 / 插话 / 停止 / 存草稿。
//! 数值取自 Chromium 计算样式（_tmp/gpui/ref/ref-direct.json）与 theme.css 里非 HUD 的那一套。

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::{InteractiveElementExt as _, ScrollBounce},
    component::{
        input::{Textarea, TextareaState},
        message_scroller::MessageScroller,
        scroll::{Scrollbar, ScrollbarMode},
    },
    prelude::FluentBuilder as _, *,
};
use serde_json::json;

use crate::{
    data::{self, entry_busy, Attachment, Entry},
    harness_key, inquiries::IGNORED_ANSWER, md, motion, prefs,
    snapshot::base_agent,
    text::{Kind as TextKind, Paragraph, Span},
    thumb,
    transport::invoke,
    types::{ChatQuestion, ConversationDetail, Discussion, Message, ModelOption, RunRecord, RunToolEvent, RuntimeSnapshot, Session},
    ui::{self, icon, page_header, primary_button, Face, INK, LINE},
    Hub, Thumbs,
};

/// F-1 的 hud.rs / sidebar.rs 还按这个旧名字调用（函数已挪到 data.rs）。
pub use data::visible_question_reply as strip_question_blocks;

/// 原生支持中途插话的成员（和 room.rs 同一份规则）。
pub const NATIVE_STEER: [&str; 2] = ["codex-win", "claude-win"];

/// 淡紫灰（--faint）与次要正文色。
pub const FAINT: u32 = 0x7f86a3;
pub const MUTED: u32 = 0x666d8c;

/// 私聊 / 群聊页的状态（网页里散在全局变量里；这里按会话存一份）。
#[derive(Clone)]
pub struct Chat {
    pub conversation: String,
    /// 组装消息用的签名：会话、消息、运行中的正文长度变了才重排。
    pub sig: String,
    pub entries: Rc<Vec<Entry>>,
    pub sending: bool,
    /// 模型 / 思考强度面板、群聊设置面板。
    pub model_open: bool,
    pub discussion_open: bool,
    pub participants: Vec<String>,
    pub rounds: i64,
    /// 这个会话最近一次讨论（discussion-state 推送来的）。
    pub discussion: Option<Discussion>,
    /// 模型设置改的是哪位成员（群聊可切换）。
    pub settings_agent: String,
    /// 模型栏里选中的提供商（按成员记，只影响显示哪些模型）。
    pub provider_pick: HashMap<String, String>,
    /// 设置保存排队（main.ts 的 settingsQueue / settingsPending）：一次只发一个，保存中不能发消息。
    pub settings_queue: std::collections::VecDeque<SettingsOp>,
    pub settings_inflight: bool,
    pub settings_last: Option<(String, Option<String>, Option<String>)>,
    /// 模型浮层里展开着的下拉（member / provider / model / profile / effort）。
    pub select_open: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub enum SettingsOp { Model { agent: String, model: Option<String>, effort: Option<String> }, Profile { profile: Option<String> } }

impl Chat {
    pub fn saving(&self) -> bool { self.settings_inflight || !self.settings_queue.is_empty() }
}

impl Chat {
    fn new(detail: &ConversationDetail) -> Self {
        let room = detail.conversation.id.clone();
        let members = detail.conversation.members.clone();
        let gp = crate::dialogs::load_discussion_prefs(&room, &members);
        Self {
            conversation: room,
            sig: String::new(),
            entries: Rc::new(Vec::new()),
            sending: false,
            model_open: false,
            discussion_open: false,
            participants: gp.participants,
            rounds: gp.rounds as i64,
            discussion: None,
            settings_agent: members.first().cloned().unwrap_or_default(),
            provider_pick: HashMap::new(),
            settings_queue: Default::default(),
            settings_inflight: false,
            settings_last: None,
            select_open: None,
        }
    }

    fn save_discussion(&self) {
        crate::dialogs::save_discussion_prefs(
            &self.conversation,
            &crate::dialogs::DiscussionPrefs {
                participants: self.participants.clone(),
                rounds: self.rounds.clamp(1, 3) as u32,
            },
        );
    }
}

// ---------------- 展开状态 / 右键菜单 / 问答弹窗（私聊、成员会话共用） ----------------

/// 要删的、要复制的那条消息（message_menu.ts 的 MessageTarget 加上正文）。
#[derive(Clone)]
pub struct MsgTarget { pub conversation: String, pub kind: &'static str, pub id: String, pub text: String }
pub(crate) struct MsgMenu { pub(crate) at: Point<Pixels>, pub(crate) target: Option<MsgTarget>, pub(crate) selected: Option<String> }
pub(crate) struct AnswerState {
    pub(crate) q: ChatQuestion,
    pub(crate) input: Entity<TextareaState>,
    pub(crate) selected_option: Option<usize>,
    pub(crate) option_open: bool,
    pub(crate) guard: ui::ModalBackdropGuard,
    pub(crate) busy: bool,
    pub(crate) error: String,
}

/// 右键菜单、作答弹窗、收回确认：放在 Hub 里，main.rs 的 Esc 分层先问它们再决定停不停回复。
#[derive(Default)]
pub struct OverlayState {
    menu: Option<MsgMenu>,
    pub(crate) answer: Option<AnswerState>,
    reclaim: Option<(String, String)>,
}
impl OverlayState {
    pub fn transient_open(&self) -> bool {
        self.menu.is_some() || self.answer.as_ref().is_some_and(|a| a.option_open)
    }
    pub fn has_modal(&self) -> bool { self.answer.is_some() || self.reclaim.is_some() }
    pub fn close_transient(&mut self) {
        self.menu = None;
        if let Some(a) = self.answer.as_mut() { a.option_open = false; }
    }
    pub fn close_modal(&mut self) -> bool {
        self.answer.take().is_some() || self.reclaim.take().is_some()
    }
    pub(crate) fn msg_menu(&self) -> Option<&MsgMenu> {
        self.menu.as_ref()
    }
    pub fn any(&self) -> bool { self.transient_open() || self.has_modal() }
    pub fn clear(&mut self) { *self = Self::default(); }
}
/// 拖动输入框顶边：（按下时的 y，按下时的高度，现在的高度）。
struct ComposerDrag { y: f32, from: f32, now: f32 }

thread_local! {
    // 思考 / 工具的展开：用户点过的记下来，没点过的按默认（思考中展开、其余收起）。
    static CHOSEN: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    static SCROLLS: RefCell<HashMap<String, ScrollHandle>> = RefCell::new(HashMap::new());
    static BOX_FOCUSES: RefCell<HashMap<String, FocusHandle>> = RefCell::new(HashMap::new());
    static OPENING_CLIENT: Cell<bool> = Cell::new(false);
    static DRAG: RefCell<Option<ComposerDrag>> = RefCell::new(None);
    // 失败重试复用同一个 messageId（后端据此幂等）；正在停下上一条回复、停下后再发的会话。
    static RETRY: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static WAITING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static BACKDROP_CLOSED: Cell<Option<Instant>> = Cell::new(None);
}

/// 同一个会话里同样内容的消息重发，沿用上次的 messageId；发成功了再 forget。
pub fn message_id_for(room: &str, content: &str) -> String {
    RETRY.with(|m| m.borrow_mut().entry(format!("{room}\u{0}{content}")).or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone())
}
pub fn forget_message_id(room: &str, content: &str) { RETRY.with(|m| { m.borrow_mut().remove(&format!("{room}\u{0}{content}")); }); }

/// 输入框 maxlength=16000。
pub const MAX_CHARS: usize = 16000;
pub fn too_long(text: &str) -> bool { text.chars().count() > MAX_CHARS }

/// 点遮罩关掉面板和点开面板的按钮是同一下点击：刚被遮罩关掉的 300ms 内，按钮不要再把它打开。
pub fn recently_closed_by_backdrop() -> bool { BACKDROP_CLOSED.with(|b| b.get().is_some_and(|t| t.elapsed() < Duration::from_millis(300))) }

pub fn disclosed(key: &str, default: bool) -> bool { CHOSEN.with(|m| m.borrow().get(key).copied().unwrap_or(default)) }

fn scroll_handle(key: &str) -> ScrollHandle { SCROLLS.with(|m| m.borrow_mut().entry(key.to_string()).or_default().clone()) }

fn box_focus_handle(key: &str, cx: &mut App) -> FocusHandle {
    BOX_FOCUSES.with(|m| m.borrow_mut().entry(key.to_string()).or_insert_with(|| cx.focus_handle()).clone())
}

/// 把一个铺满父元素的浮层放到整个窗口上（页面只占右侧，弹窗要盖住侧栏）。
fn window_overlay(window: &Window, child: AnyElement) -> AnyElement {
    let vp = window.viewport_size();
    deferred(anchored().position(point(px(0.), px(0.))).child(div().relative().w(vp.width).h(vp.height).child(child))).with_priority(5).into_any_element()
}

impl Hub {
    /// 展开 / 收起一块（思考、工具）：解除 tail 吸底锁定以保持本行不动、向下展开，并起播高度展开/收起动效。
    pub fn toggle_disclosure(&mut self, key: String, now: bool, ix: usize, cx: &mut Context<Self>) {
        let next = !now;
        CHOSEN.with(|m| m.borrow_mut().insert(key.clone(), next));
        let view_key = self.current_view_key();
        self.motion.disclosures.toggle(&key, next, ix, view_key, Instant::now());
        let top = self.scroller.read(cx).logical_scroll_top();
        self.scroller.update(cx, |s, cx| {
            // 列表贴底跟随时 remeasure 会把底边粘住、把点击行往上顶飞；先钉死当前视口顶部偏移再重测。
            if s.is_following_tail() && top.item_ix < s.item_count() {
                s.scroll_to_offset(top, cx);
            }
            if ix < s.item_count() {
                s.remeasure_items(ix..ix + 1, cx);
            }
        });
        cx.notify();
    }

    pub fn open_message_menu(&mut self, target: MsgTarget, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let sel = crate::text::selected_text(window, cx);
        let selected = (!sel.is_empty()).then_some(sel);
        self.chat_overlay.menu = Some(MsgMenu { at, target: Some(target), selected });
        cx.notify();
    }

    pub fn open_selection_menu(&mut self, selected: String, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.chat_overlay.menu = Some(MsgMenu { at, target: None, selected: Some(selected) });
        cx.notify();
    }

    pub fn close_message_menu(&mut self, cx: &mut Context<Self>) {
        if self.chat_overlay.menu.take().is_some() { cx.notify(); }
    }

    /// message_menu 的「删除消息」：只删本机这一条，成功后重载列表和当前会话。
    pub fn delete_message(&mut self, target: MsgTarget, window: &mut Window, cx: &mut Context<Self>) {
        let task = invoke::<serde_json::Value>(cx, "remove_conversation_item", json!({ "conversationId": target.conversation, "kind": target.kind, "id": target.id }));
        cx.spawn_in(window, async move |this, cx| {
            match task.await {
                Ok(_) => {
                    let _ = this.update(cx, |this, cx| {
                        this.refresh_list_via_window(false, cx);
                        this.reload_detail(cx);
                        this.reload_room(cx);
                        this.toast("本机记录已删除", false, cx);
                    });
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    /// 回答私聊 / 成员会话里的提问：弹出作答窗（chat_questions.ts 的 answerDialog）。
    pub fn open_answer(&mut self, q: ChatQuestion, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextareaState::new(window, cx));
        input.update(cx, |s, cx| { s.set_placeholder("选择一个选项，或输入你的回答；可粘贴或拖入文件…", window, cx); s.focus(window, cx); });
        self.chat_overlay.answer = Some(AnswerState {
            q,
            input,
            selected_option: None,
            option_open: false,
            guard: ui::ModalBackdropGuard::default(),
            busy: false,
            error: String::new(),
        });
        cx.notify();
    }

    pub fn close_answer(&mut self, cx: &mut Context<Self>) {
        if self.chat_overlay.answer.take().is_some() { cx.notify(); }
    }

    /// 提交回答（content 为空串时取输入框；「忽略」传 IGNORED_ANSWER）。
    pub fn submit_answer(&mut self, ignore: bool, cx: &mut Context<Self>) {
        let Some((q, content)) = (|| {
            let st = self.chat_overlay.answer.as_mut()?;
            if st.busy { return None; }
            let content = if ignore { IGNORED_ANSWER.to_string() } else { st.input.read(cx).value().to_string() };
            if content.trim().is_empty() { st.error = "请先选择一个选项或输入回答".into(); return None; }
            st.busy = true;
            st.error.clear();
            Some((st.q.clone(), content))
        })() else { cx.notify(); return };
        let task = invoke::<serde_json::Value>(cx, "answer_chat_question", json!({ "conversationId": q.conversation_id, "questionId": q.id, "content": content }));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => { this.chat_overlay.answer = None; this.after_question_change(cx); }
                    Err(e) => if let Some(st) = this.chat_overlay.answer.as_mut() { st.busy = false; st.error = e; },
                }
                cx.notify();
            });
        }).detach();
    }

    /// 取消等待（mode == deferred 的提问）。
    pub fn cancel_question(&mut self, q: ChatQuestion, cx: &mut Context<Self>) {
        let task = invoke::<serde_json::Value>(cx, "cancel_chat_question", json!({ "conversationId": q.conversation_id, "questionId": q.id }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(_) => { let _ = this.update(cx, |this, cx| this.after_question_change(cx)); }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    /// 回答 / 取消后：刷新待答角标和当前会话里的问答卡（main.ts 的 refreshQuestionState）。
    fn after_question_change(&mut self, cx: &mut Context<Self>) {
        self.poll_pending_questions_once(cx);
        self.reload_detail(cx);
        self.reload_room(cx);
    }

    /// 「在 CLI 中打开」；已交给 CLI 时是「收回到同席」，先问一句（它会结束 CLI 窗口）。
    pub fn toggle_cli(&mut self, agent: String, conv: String, _window: &mut Window, cx: &mut Context<Self>) {
        let name = self.member_name(&agent);
        if self.is_handed_off(&agent, &conv) {
            self.chat_overlay.reclaim = Some((agent, conv));
            cx.notify();
            return;
        }
        let task = invoke::<serde_json::Value>(cx, "open_in_cli", json!({ "conversationId": conv, "agentId": base_agent(&agent) }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(_) => { let _ = this.update(cx, |this, cx| this.toast(format!("已交给 {name} 的 CLI；同席暂停这条会话，关闭 CLI 窗口后自动收回"), false, cx)); }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    fn reclaim_cli(&mut self, cx: &mut Context<Self>) {
        let Some((agent, conv)) = self.chat_overlay.reclaim.take() else { return };
        let task = invoke::<serde_json::Value>(cx, "reclaim_cli_session", json!({ "conversationId": conv, "agentId": base_agent(&agent) }));
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
        }).detach();
    }

    /// 打开成员自己的客户端；一次只放一个请求。
    pub fn open_client(&mut self, agent: String, cx: &mut Context<Self>) {
        if OPENING_CLIENT.with(|b| b.replace(true)) { return; }
        let name = self.member_name(&agent);
        let task = invoke::<String>(cx, "open_agent_client", json!({ "agentId": base_agent(&agent) }));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                OPENING_CLIENT.with(|b| b.set(false));
                match result {
                    Ok(msg) => this.toast(msg, false, cx),
                    Err(e) => this.toast(format!("{name}：{e}"), false, cx),
                }
                cx.notify();
            });
        }).detach();
    }
}

/// 接口里的「在 CLI 中打开」「打开客户端」只给支持的成员露出（main.ts 的 clientAgents / albion 例外）。
pub const CLIENT_AGENTS: [&str; 4] = ["hermes-win", "codex-win", "dsh-win", "claude-win"];
pub fn shows_cli_button(base: &str) -> bool { base != "albion-wsl" }
pub fn shows_client_button(member: &str) -> bool { CLIENT_AGENTS.contains(&member) }

/// 页面底部要叠上去的浮层：右键菜单、作答弹窗、收回确认。
pub fn overlays(hub: &Hub, window: &Window, cx: &mut Context<Hub>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if let Some(el) = Hub::render_message_context_menu(hub, window, cx) {
        out.push(window_overlay(window, el));
    }
    if let Some(el) = Hub::render_answer_modal(hub, window, cx) {
        out.push(window_overlay(window, el));
    }
    if let Some((agent, _)) = hub.chat_overlay.reclaim.clone() {
        let name = hub.member_name(&agent);
        let body = div().flex().flex_col().gap(px(14.))
            .child(div().text_size(px(13.)).line_height(px(21.)).text_color(rgb(0x4b5373)).child(format!("收回到同席会结束 {name} 的 CLI 窗口（CLI 里已说的内容都保存在会话里）。继续？")))
            .child(div().flex().justify_end().gap(px(10.))
                .child(small_button("reclaim-no", "取消").on_click(cx.listener(|this, _, _, cx| { this.chat_overlay.reclaim = None; cx.notify(); })))
                .child(primary_button("reclaim-yes", Hsla::from(rgb(0x8c84c2)), "继续", false).on_click(cx.listener(|this, _, _, cx| this.reclaim_cli(cx)))));
        let modal = ui::modal_shell("reclaim-modal", 420., "收回到同席", "", 1., ui::ModalBackdropGuard::default(), body.into_any_element(),
            cx.listener(|this, _, _, cx| { this.chat_overlay.reclaim = None; cx.notify(); }));
        out.push(window_overlay(window, div().id("reclaim-focus").absolute().inset_0().child(modal).into_any_element()));
    }
    out
}

// ---------------- 消息列表的键盘上翻（G-059） ----------------

thread_local! { static LIST_FOCUS: RefCell<Option<FocusHandle>> = RefCell::new(None); }

impl Hub {
    /// 焦点在消息列表上时：↑ / PageUp / Home 往上翻，同时停掉自动跟到底（main.ts 的 keydown 上翻暂停）。
    pub fn scroll_list_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let n = self.scroller.read(cx).item_count();
        if n == 0 { return; }
        let top = self.scroller.read(cx).logical_scroll_top();
        let ix = top.item_ix.min(n - 1);
        let to = match key {
            "home" => 0,
            "up" if top.offset_in_item > px(1.) && top.item_ix < n => ix,
            _ => ix.saturating_sub(1),
        };
        self.scroller.update(cx, |s, cx| s.scroll_to_item(to, cx));
        cx.notify();
    }
}

/// 把消息列表包成可聚焦的区域：点一下拿到焦点，之后上翻键才作用在列表上（输入框有焦点时上下键归输入框）。
pub fn scroll_area(list: AnyElement, cx: &mut Context<Hub>) -> Stateful<Div> {
    let focus = LIST_FOCUS.with(|f| f.borrow_mut().get_or_insert_with(|| cx.focus_handle()).clone());
    let click_focus = focus.clone();
    div().id("msg-area").flex_1().min_h_0().flex().flex_col().track_focus(&focus)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if !crate::text::inner_focus_claimed() {
                crate::text::mark_list_focus_claimed();
                window.focus(&click_focus, cx);
            }
        })
        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
            let key = ev.keystroke.key.as_str();
            if matches!(key, "up" | "pageup" | "home") && !ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt { this.scroll_list_key(key, cx); cx.stop_propagation(); }
        }))
        .child(list)
}

// ---------------- 新消息浮现（G-026） ----------------

/// 记下这一帧各条消息的浮现进度（opacity, 向下偏移）；会话刚切过来时已有的整批不播，之后新出现的才播。
pub fn arrive_frames<'a>(hub: &mut Hub, view: &str, ids: impl Iterator<Item = &'a str>) -> Rc<HashMap<String, (f32, f32)>> {
    let now = hub.motion.now();
    let ids: Vec<&str> = ids.collect();
    hub.motion.arrivals.observe(view, ids.iter().copied(), now);
    Rc::new(ids.iter().filter_map(|id| hub.motion.arrivals.frame(id, now).map(|f| (id.to_string(), (f.opacity, f.offset_y)))).collect())
}

/// 套上浮现：淡入并从下面几 px 浮上来（相对定位偏移，不改兄弟布局）。
pub fn arrive_wrap(el: AnyElement, frame: Option<&(f32, f32)>) -> AnyElement {
    match frame {
        Some((opacity, dy)) => div().w_full().opacity(*opacity).relative().top(px(*dy)).child(el).into_any_element(),
        None => el,
    }
}

// ---------------- 输入框高度（自动增高 + 顶边拖动，G-027） ----------------

/// 输入框现在的高度：随内容长高（到 200 封顶），拖过的取更大的；拖动中用实时值。
pub fn composer_h(hub: &Hub, window: &Window, cx: &App, min: f32, line: f32) -> f32 {
    if let Some(h) = DRAG.with(|d| d.borrow().as_ref().map(|d| d.now)) { return h.clamp(min, ui::COMPOSER_DRAG_MAX_H); }
    let value = hub.input.read(cx).value().to_string();
    let width = (f32::from(window.viewport_size().width) - 360.).max(240.);
    ui::estimate_textarea_height(&value, width, line, min, ui::COMPOSER_AUTO_MAX_H, hub.composer_height)
}

/// 输入框顶边的 9px 拖动把手。
pub fn composer_handle(hub: &Hub, current: f32, cx: &mut Context<Hub>) -> Stateful<Div> {
    let dragging = DRAG.with(|d| d.borrow().is_some());
    ui::composer_resizer("composer-resizer", hub.btn, dragging,
        move |ev, _, _| DRAG.with(|d| *d.borrow_mut() = Some(ComposerDrag { y: f32::from(ev.position.y), from: current, now: current })),
        { let hub = cx.weak_entity(); move |_, _, cx| { let _ = hub.update(cx, |this, cx| this.set_composer_height(None, cx)); } })
}

/// 页面根上接住拖动：移动时改实时高度，松手存进 hub.composerHeight。
pub fn composer_drag_root(root: Div, cx: &mut Context<Hub>) -> Div {
    root
        .on_mouse_move(cx.listener(|_, ev: &MouseMoveEvent, _, cx| {
            if DRAG.with(|d| d.borrow_mut().as_mut().map(|d| d.now = d.from + (d.y - f32::from(ev.position.y))).is_some()) { cx.notify(); }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if let Some(d) = DRAG.with(|d| d.borrow_mut().take()) { this.set_composer_height(Some(d.now.clamp(ui::COMPOSER_MIN_H, ui::COMPOSER_DRAG_MAX_H)), cx); }
        }))
}

// ---------------- 思考 / 工具的展开视图（私聊 chat 与成员会话 room 各一套数值） ----------------

/// 限高可滚动容器（带常显细垂直滑条，对齐 Tauri 版 overflow: auto + overscroll-behavior: contain）：
/// - `outer` 负责圆角、底色、边框与 `max_h` 裁边，不直接承载内容，避免 GPUI 在同节点 `max_h + overflow_y_scroll` 下截断文本；
/// - 中层 `scroll_area` 挂 `overflow_y_scroll` + `track_scroll` + `lock_scroll_axis`，并包一层 `gpui_kit::base::ScrollBounce`：
///   外层 `MessageScroller` 同样用 `ScrollBounce` 在 Capture 阶段按全局 `ScrollOwner` 抢占滚轮，
///   内层包 `ScrollBounce` 才能在 Capture 阶段覆盖 `ScrollOwner` 接管滚轮并阻止穿透到主会话（不溢出时不抢占）；
/// - 内层 `content` 设 `flex_none()` 且不挂 `max_h`，确保长文本/多行输出完整排版并可滚到底；
/// - 点击/拖滑条时把焦点转给本框，支持键盘上下翻页。
pub(crate) fn scrollable_box(
    id: impl Into<SharedString>,
    handle: &ScrollHandle,
    max_h: f32,
    outer: Div,
    content: Div,
    cx: &mut App,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let area_id = SharedString::from(format!("{id}-area"));
    let bounce_id = SharedString::from(format!("{id}-bounce"));
    let sb_id = SharedString::from(format!("{id}-sb"));
    let focus = box_focus_handle(id.as_ref(), cx);
    let click_focus = focus.clone();
    let h_key = handle.clone();
    let scroll_area = div()
        .id(area_id)
        .w_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .track_scroll(handle)
        .lock_scroll_axis()
        .child(content.w_full().min_w_0().flex_none());
    outer
        .id(id)
        .w_full()
        .min_w_0()
        .max_h(px(max_h))
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .track_focus(&focus)
        // 点击或拖动框内时把焦点转给当前框（不 stop_propagation，让 SelectionLayer 可在框内拖选文字；
        // 外层 msg-area 通过 inner_focus_claimed() 避让，不抢回焦点）。
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            crate::text::mark_inner_focus_claimed();
            window.focus(&click_focus, cx);
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.modifiers.control || ev.keystroke.modifiers.alt {
                return;
            }
            let max_y = h_key.max_offset().y;
            if max_y <= px(0.5) {
                return;
            }
            let cur = h_key.offset();
            let page = (h_key.bounds().size.height - px(24.)).max(px(60.));
            let next_y = match ev.keystroke.key.as_str() {
                "up" => Some((cur.y + px(40.)).min(px(0.))),
                "down" => Some((cur.y - px(40.)).max(-max_y)),
                "pageup" => Some((cur.y + page).min(px(0.))),
                "pagedown" => Some((cur.y - page).max(-max_y)),
                "home" => Some(px(0.)),
                "end" => Some(-max_y),
                _ => None,
            };
            if let Some(y) = next_y {
                h_key.set_offset(point(cur.x, y));
                window.refresh();
                cx.stop_propagation();
            }
        })
        .child(ScrollBounce::new(bounce_id, handle, scroll_area))
        .child(
            div()
                .absolute()
                .inset_0()
                .child(
                    Scrollbar::vertical(handle)
                        .id(sb_id)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
        )
}

/// 思考：收起一行「› 已思考 / 思考中」，点开看全文。chat 的数值照 .thought（11px/18.15、最高 220），
/// room 照 .agent-turn-thought（等宽 12px/1.85、最高 250、左 2px 线）。流式贴底：已经在底部才继续跟。
pub fn thought_view(key: String, text: &str, live: bool, ix: usize, member: bool, hub: &WeakEntity<Hub>, disclosures: &motion::DisclosureTracker, now: Instant, cx: &mut App) -> AnyElement {
    let open = disclosed(&key, live);
    let handle = scroll_handle(&key);
    if open && live {
        let max = handle.max_offset().y;
        if max <= px(0.) || (-handle.offset().y + px(8.)) >= max { handle.scroll_to_bottom(); }
    }
    let (toggle_key, hub) = (key.clone(), hub.clone());
    let pill = div().id(SharedString::from(format!("thought-{key}"))).flex().items_center().gap(px(5.)).py(px(2.)).cursor_pointer()
        .text_size(px(if member { 12. } else { 11. })).text_color(rgb(if member { 0x8993a2 } else { 0x7b838d }))
        .hover(|d| d.text_color(rgb(0x4b5373)))
        .on_click(move |_, _, cx| { let (k, h) = (toggle_key.clone(), hub.clone()); let _ = h.update(cx, |this, cx| this.toggle_disclosure(k, open, ix, cx)); })
        .child(div().text_size(px(12.)).child(if open { "⌄" } else { "›" }))
        .child(if live { "思考中…" } else { "已思考" });
    let body = disclosures.wrap(&key, open, now, || {
        let box_el = if member {
            scrollable_box(
                format!("thought-body-{key}"),
                &handle,
                250.,
                div().border_l_2().border_color(rgb(0xe7ebf1)),
                div().pl(px(14.)).pr(px(14.)).py(px(4.)).child(Paragraph::mono(text, 12., 22.2, rgb(0x8490a2).into())),
                cx,
            )
        } else {
            scrollable_box(
                format!("thought-body-{key}"),
                &handle,
                220.,
                div().rounded_tr(px(8.)).rounded_br(px(8.)).border_l_2().border_color(rgb(0xdfe2e6)).bg(rgba(0xffffff4d)),
                div().pl(px(11.)).pr(px(14.)).py(px(9.)).child(Paragraph::new(vec![Span { text: text.to_string(), kind: TextKind::Plain }], 11., 18.15, rgb(0x6a727c).into())),
                cx,
            )
        };
        div().w_full().pt(px(if member { 10. } else { 6. })).child(box_el).into_any_element()
    });
    div().w_full().flex().flex_col().items_start()
        .when(member, |d| d.mb(px(14.)))
        .when(!member, |d| d.pl(px(3.)).mt(px(8.)).mb(px(6.)))
        .child(pill).children(body).into_any_element()
}

/// 工具块里输入/输出 `pre` 的三套数值，全部照 `src/` 的 CSS：
/// - `Inline`：气泡里穿插的单次调用 = styles.css `.tool-inline pre`（margin 4px 0 6px 26px、
///   padding 8px 10px、radius 6、11px/1.6、#57677b、max-height 220；theme.css 第二轮底色 rgb(255 255 255 / .3)）；
/// - `Event`：气泡里「汇总工具」展开的每一条 = styles.css `.message-tool-event pre`
///   （margin 5px 0 0、padding 7px、radius 5、10px/1.6、#737d89、max-height 180、白底）；
/// - `Agent`：成员会话 = agent_transcript.css `.agent-tool-detail pre`
///   （margin 8px 0、padding 10px 12px、radius 6、12px/1.7、#748195、max-height 280、#f7f8fa）。
#[derive(Clone, Copy)]
enum ToolPre {
    Inline,
    Event,
    Agent,
}

fn tool_pre(text: &str, kind: ToolPre, key: &str, cx: &mut App) -> Div {
    let (pt, pb, pl, px_, py_, radius, max, size, line, bg, color) = match kind {
        ToolPre::Inline => (4., 6., 26., 10., 8., 6., 220., 11., 17.6, rgba(0xffffff4d), 0x57677b),
        ToolPre::Event => (5., 0., 0., 7., 7., 5., 180., 10., 16., rgba(0xffffffff), 0x737d89),
        ToolPre::Agent => (8., 8., 0., 12., 10., 6., 280., 12., 20.4, rgba(0xf7f8faff), 0x748195),
    };
    let handle = scroll_handle(key);
    let inner = scrollable_box(
        key.to_string(),
        &handle,
        max,
        div().rounded(px(radius)).bg(bg),
        div()
            .pl(px(px_))
            .pr(px(px_ + 6.))
            .py(px(py_))
            .child(Paragraph::mono(text, size, line, rgb(color).into())),
        cx,
    );
    div().w_full().min_w_0().pt(px(pt)).pb(px(pb)).pl(px(pl)).child(inner)
}

/// 穿插在回复里的单次工具调用（tool_activity.ts 的 toolLine）：「›_ 标题 [进行中/失败]」，点开看输入输出。
/// `member` = 成员会话页（agent_transcript.css 的 `.agent-tool-detail`：左边缩进 15px、块间距 9px）。
pub fn tool_line(entry_id: &str, e: &RunToolEvent, ix: usize, member: bool, hub: &WeakEntity<Hub>, disclosures: &motion::DisclosureTracker, now: Instant, cx: &mut App) -> AnyElement {
    let key = format!("tool:{entry_id}:{}", e.event_id);
    let open = disclosed(&key, false);
    let status = match e.status.as_str() { "running" => "进行中", "failed" => "失败", _ => "" };
    let glyph_bg = match e.status.as_str() { "running" => 0x6f8fb8, "failed" => 0xc46a6a, _ => 0x9aa3ad };
    let (k, hub) = (key.clone(), hub.clone());
    let head_color = if member { 0x748195 } else { 0x7b838d };
    let body = disclosures.wrap(&key, open, now, || {
        div().w_full().children(
            [e.input.as_deref(), e.output.as_deref()].into_iter().flatten().filter(|t| !t.is_empty()).enumerate()
                .map(|(i, t)| tool_pre(t, if member { ToolPre::Agent } else { ToolPre::Inline }, &format!("{key}-pre{i}"), cx))
        ).into_any_element()
    });
    div().w_full().flex().flex_col()
        .when(member, |d| d.mt(px(9.)))
        .when(!member, |d| d.pl(px(3.)).my(px(4.)))
        .text_size(px(12.)).text_color(rgb(head_color)).min_w_0()
        .child(div().id(SharedString::from(key.clone())).flex().items_center().gap(px(8.)).pl(px(0.)).pr(px(4.)).py(px(3.)).rounded(px(6.)).cursor_pointer().hover(|d| d.bg(rgb(0xf0f2f4)))
            .on_click(move |_, _, cx| { let (k, h) = (k.clone(), hub.clone()); let _ = h.update(cx, |this, cx| this.toggle_disclosure(k, open, ix, cx)); })
            // 显式行高 12px（对齐 styles.css .tool-glyph 的 10px Cascadia Code normal 行高），避免 GPUI 默认 1.618 行高把小图标上下拉过宽。
            .child(div().flex_none().px(px(3.)).py(px(1.)).rounded(px(3.)).bg(rgb(glyph_bg)).font_family(ui::MONO).text_size(px(10.)).line_height(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(white()).child("›_"))
            .child(div().min_w_0().truncate().child(if e.title.is_empty() { e.kind.clone() } else { e.title.clone() }))
            .when(!status.is_empty(), |d| d.child(div().flex_none().text_color(rgb(0xa0a8b2)).child(status))))
        .children(body)
        .into_any_element()
}

/// 没有位置标记的工具调用汇总（tool_activity.ts 的 toolActivity）：「› 最近一项  完成 · N 项」，点开逐项看。
pub fn tool_summary(entry_id: &str, events: &[RunToolEvent], ix: usize, member: bool, hub: &WeakEntity<Hub>, disclosures: &motion::DisclosureTracker, now: Instant, cx: &mut App) -> Option<AnyElement> {
    let last = events.last()?;
    let key = format!("tools:{entry_id}");
    let open = disclosed(&key, false);
    let (k, hub2) = (key.clone(), hub.clone());
    let head = div().id(SharedString::from(key.clone())).flex().items_center().gap(px(7.)).max_w_full().px(px(10.)).py(px(5.)).rounded(px(8.)).bg(rgba(0xffffff4d)).cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffff80))).text_size(px(12.)).text_color(rgb(MUTED))
        .on_click(move |_, _, cx| { let (k, h) = (k.clone(), hub2.clone()); let _ = h.update(cx, |this, cx| this.toggle_disclosure(k, open, ix, cx)); })
        .child(div().flex_none().text_color(rgb(FAINT)).child(if open { "⌄" } else { "›" }))
        .child(div().min_w_0().truncate().child(if last.title.is_empty() { last.kind.clone() } else { last.title.clone() }))
        .child(div().flex_none().text_size(px(11.)).text_color(rgb(0x8491a1)).child(format!("{} · {} 项", data::tool_status(&last.status), events.len())));
    let history = disclosures.wrap(&key, open, now, || {
        let handle = scroll_handle(&format!("{key}-history"));
        let mut list = div().flex().flex_col().pr(px(10.));
        for ev in events {
            let ek = format!("tooldetail:{entry_id}:{}", ev.event_id);
            let eopen = disclosed(&ek, false);
            let (k, hub3) = (ek.clone(), hub.clone());
            let title = if ev.title.is_empty() { ev.kind.clone() } else { ev.title.clone() };
            let detail_body = disclosures.wrap(&ek, eopen, now, || {
                div().w_full().children([ev.input.as_deref(), ev.output.as_deref()].into_iter().flatten().filter(|t| !t.is_empty()).enumerate()
                    .map(|(i, t)| tool_pre(t, if member { ToolPre::Agent } else { ToolPre::Event }, &format!("{ek}-pre{i}"), cx))).into_any_element()
            });
            list = list.child(div().mt(px(if member { 9. } else { 5. })).px(px(if member { 0. } else { 8. })).py(px(if member { 0. } else { 6. })).text_color(rgb(0x748195))
                .when(!member, |d| d.border_l_2().border_color(rgb(0xdfe3e8)).bg(rgba(0xffffff4d)))
                .child(div().id(SharedString::from(ek.clone())).flex().items_center().justify_between().gap(px(10.)).text_size(px(12.)).cursor_pointer()
                    .on_click(move |_, _, cx| { let (k, h) = (k.clone(), hub3.clone()); let _ = h.update(cx, |this, cx| this.toggle_disclosure(k, eopen, ix, cx)); })
                    .child(div().min_w_0().truncate().child(title)).child(div().flex_none().text_color(rgb(0x9ca6b3)).child(data::tool_status(&ev.status))))
                .children(detail_body));
        }
        div().w_full().pt(px(4.)).pl(px(if member { 15. } else { 4. }))
            .child(scrollable_box(format!("{key}-history"), &handle, 240., div(), list, cx))
            .into_any_element()
    });
    Some(div().w_full().flex().flex_col().items_start().when(!member, |d| d.pl(px(3.))).my(px(6.)).child(head).children(history).into_any_element())
}

/// 回复里还没被「穿插」带走的工具调用（旧消息没有位置标记）。
pub fn loose_tools(e: &Entry, flow: Option<&[data::FlowPart]>) -> Vec<RunToolEvent> {
    let placed: HashSet<&str> = flow.into_iter().flatten().filter(|p| p.kind == data::FlowKind::Tool).map(|p| p.text.as_str()).collect();
    e.tools.iter().filter(|t| !placed.contains(t.event_id.as_str())).cloned().collect()
}

// ---------------- 记录组装 ----------------

fn tools_of(events: &[RunToolEvent]) -> Vec<RunToolEvent> {
    events.iter().filter(|e| !matches!(e.kind.as_str(), "userMessage" | "hookPrompt" | "plan" | "functionCallOutput")).cloned().collect()
}

/// 聊天记录：存下的消息，加上各成员在这个会话里正在进行（或刚结束、还没落库）的那次运行。
/// 对应 agent_timeline.ts 的 agentTimeline；群聊里每个参与成员各有一条运行，按会话合到一起。
pub fn entries(detail: &ConversationDetail, runtimes: &HashMap<String, RuntimeSnapshot>) -> Vec<Entry> {
    let room = detail.conversation.id.as_str();
    let mut rows: Vec<Entry> = detail.messages.iter().map(|m| {
        let (body, attachments) = data::strip_attachments(&m.content);
        let body = if m.sender_id == "user" { body } else { data::visible_question_reply(&body, m.status == "streaming") };
        Entry {
            id: format!("message:{}", m.id), at: m.created_at, agent: m.sender_id != "user", author: m.sender_id.clone(), body,
            thought: m.thought.clone(), tools: tools_of(&m.tool_events), status: m.status.clone(), error: None,
            message_id: Some(m.id.clone()), attachments, steers: HashMap::new(),
        }
    }).collect();
    for (agent, snapshot) in runtimes.iter() {
        for run in data::runs_in(Some(snapshot), room) {
            let key = format!("message:{}", run.record.assistant_message_id);
            let saved = rows.iter().position(|e| e.id == key);
            if !(entry_busy(&run.record.status) || saved.is_some()) { continue; }
            let at = saved.map(|i| rows[i].at)
                .or_else(|| detail.messages.iter().find(|m| m.id == run.record.user_message_id).map(|m| m.created_at))
                .unwrap_or(detail.conversation.updated_at);
            let (body, attachments) = data::strip_attachments(&run.text);
            let body = data::visible_question_reply(&body, run.record.status == "streaming");
            let entry = Entry {
                id: key, at, agent: true, author: agent.clone(), body, thought: run.thought.clone(), tools: tools_of(&run.tool_events),
                // 刚发出还没出字的 starting / running / cancelling 一律按「正在等待或接收回复」显示（main.ts 的 streaming 映射）。
                status: if matches!(run.record.status.as_str(), "starting" | "running" | "cancelling") { "streaming".into() } else { run.record.status.clone() },
                error: run.record.error.clone(), message_id: Some(run.record.assistant_message_id.clone()), attachments, steers: HashMap::new(),
            };
            match saved { Some(i) => rows[i] = entry, None => rows.push(entry) }
        }
    }
    // 私聊里回复中途的插话跟着那条回复显示（main.ts 的 steered）；群聊不画思考和工具，插话照旧按时间排。
    if detail.conversation.kind == "direct" { data::attach_steers(&mut rows); }
    rows.sort_by(|a, b| a.at.cmp(&b.at).then((!b.agent).cmp(&(!a.agent))).then(a.id.cmp(&b.id)));
    rows
}

/// 变了才重排：会话、消息条数、最后一条（状态 / 正文长度）、各成员在这个会话里的运行与思考长度。
pub fn signature(detail: &ConversationDetail, runtimes: &HashMap<String, RuntimeSnapshot>) -> String {
    let room = detail.conversation.id.as_str();
    let mut sig = format!("{}|{}", detail.conversation.id, detail.messages.len());
    if let Some(m) = detail.messages.last() { sig.push_str(&format!("|{}:{}:{}", m.id, m.status, m.content.len())); }
    let mut runs: Vec<String> = Vec::new();
    for (agent, snapshot) in runtimes.iter() {
        for run in data::runs_in(Some(snapshot), room) {
            runs.push(format!("{agent}:{}:{}:{}:{}", run.record.assistant_message_id, run.record.status, run.text.len(), run.thought.len()));
        }
    }
    runs.sort();
    sig.push_str(&runs.join(","));
    for session in detail.sessions.iter() {
        sig.push_str(&format!("|{}={:?}/{:?}", session.agent_id, session.model, session.reasoning_effort));
    }
    for job in detail.discussions.iter().take(1) { sig.push_str(&format!("|{}:{}:{}", job.id, job.status, job.turns.len())); }
    // 问答卡回答 / 取消后状态变了，要重排。
    for q in detail.chat_questions.iter() { sig.push_str(&format!("|q{}:{}:{}", q.id, q.status, q.answer.is_some())); }
    sig
}

pub fn status_label(status: &str) -> &'static str {
    match status {
        "local_only" => "已保存到本机 · 尚未发送",
        "pending" => "正在提交原生会话",
        "delivered" => "已提交原生会话",
        "streaming" => "正在等待或接收回复",
        "completed" => "回复完成 · 已保存",
        "interrupted" => "已停止 · 保留已有内容",
        "failed" => "运行失败 · 可以发送新消息重试",
        _ => "",
    }
}

pub fn effort_label(value: &str) -> &str {
    match value {
        "none" | "off" => "关闭思考",
        "minimal" => "最少",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "很高",
        "max" => "最大",
        "ultra" => "Ultra",
        other => other,
    }
}

// ---------------- 共用小件（团队对话页也用） ----------------

/// .secondary：38 高、10/14 内边距、8 圆角、白 .55 底、白 .85 描边、11px #5d6788。
pub fn secondary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool) -> Stateful<Div> {
    div().id(id).h(px(38.)).px(px(14.)).rounded(px(8.)).flex().items_center().justify_center().gap(px(8.))
        .border_1().border_color(rgba(0xffffffd9)).bg(rgba(0xffffff8c)).text_size(px(11.)).text_color(rgb(0x5d6788))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffe6)))).when(!enabled, |d| d.opacity(0.55))
        .child(label.into())
}

/// 输入区里的无框文字钮（theme.css #save-message：透明底、--muted 字、左右内边距 10，悬停淡白）。
pub fn flat_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool) -> Stateful<Div> {
    div().id(id).h(px(38.)).px(px(10.)).rounded(px(8.)).flex().items_center().text_size(px(11.)).text_color(rgb(MUTED))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffb3)).text_color(rgb(0x4b5373)))).when(!enabled, |d| d.opacity(0.55)).child(label.into())
}

/// 页内小按钮（.project-entry-actions > .secondary：透明底、11px #59618a）。
pub fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).px(px(10.)).py(px(4.)).rounded(px(8.)).text_size(px(11.)).text_color(rgb(0x59618a)).cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffffd9))).child(label.into())
}

/// 工具胶囊（.tool-chip）：999 圆角、4/9 内边距、白 .35 底、12px #4b5373，小标 11px 淡紫灰。
/// 宽度照 theme.css `.tool-chip { max-width: 100% }`，由 `.chip-value` 的省略号收尾——
/// 不自己再压一个 72% 的上限，否则会比 Tauri 早截断。
pub fn tool_chip(id: impl Into<ElementId>, label: &str, value: String, open: bool) -> Stateful<Div> {
    // theme.css:426 `.tool-chip { max-width:100%; min-width:0; padding:6px 10px 6px 12px }` +
    // theme.css:165 `.composer .tool-chip { padding:4px 9px 4px 10px; background: rgb(255 255 255 / .4) }`。
    div().id(id).flex().items_center().gap(px(7.)).max_w_full().min_w_0().pl(px(10.)).pr(px(9.)).py(px(4.)).border_1().border_color(rgba(0x00000000)).rounded_full()
        .bg(if open { rgba(0xffffffeb) } else { rgba(0xffffff66) }).cursor_pointer().hover(|d| d.bg(rgba(0xffffffeb)))
        .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child(label.to_string()))
        .child(div().min_w_0().truncate().text_size(px(12.)).text_color(rgb(0x4b5373)).child(value))
        .child(div().flex_none().text_size(px(12.)).text_color(rgb(FAINT)).child(if open { "⌃" } else { "⌄" }))
}

/// 设置面板里的一颗选项（选中：淡紫底 + 深字）。
pub fn option_chip(id: impl Into<ElementId>, label: String, selected: bool) -> Stateful<Div> {
    div().id(id).px(px(10.)).py(px(4.)).rounded_full().text_size(px(12.)).cursor_pointer()
        .bg(if selected { rgba(0xa598d824) } else { rgba(0xffffff8c) })
        .text_color(if selected { rgb(0x5f5a8c) } else { rgb(0x666d8c) })
        .hover(|d| d.bg(rgba(0xffffffeb))).child(label)
}

/// .icon-button：34×34、8 圆角、19px 图标、#666d8c，悬停一层淡白。
pub fn icon_button(id: impl Into<ElementId>, name: &'static str) -> Stateful<Div> {
    div().id(id).size(px(34.)).flex_none().rounded(px(8.)).flex().items_center().justify_center()
        .cursor_pointer().hover(|d| d.bg(rgba(0xffffffb3))).child(icon(name, 19., rgb(0x666d8c)))
}

/// 成员头像栈（.member-stack / .stack-item / .stack-dot / .stack-toggle）：26px 圆头像叠着，右下角在线点。
/// 悬停时头像散开（margin-left -7 → -2，.2s var(--ease)），被压住的在线点露出来；悬停或面板开着时白 .9 底 + 3px 淡紫外圈。
pub fn member_stack(hub: &mut Hub, conv_id: String, roster: &[String], id: &'static str, cx: &mut Context<Hub>) -> Stateful<Div> {
    let open = hub.member_panel.open && hub.member_panel.conversation_id == conv_id;
    let (hovered, spread) = hub.motion.hover(id);
    let lit = open || hovered;
    let gap = crate::motion::lerp(-7., -2., spread);
    let step = 26. + gap;
    let mut items = Vec::new();
    for (k, agent) in roster.iter().take(5).enumerate() {
        let face = hub.agent_face(agent);
        let online = hub.runtimes.get(base_agent(agent)).is_some_and(|s| s.connection == "connected");
        let dot = ui::ringed_dot(7., if online { rgb(0x7fc4a0) } else { rgb(0xc4c8d2) }, Some((white(), 2.)));
        // 不带席位角标：网页里在线点正好压在角标上，数字看不见，只在点外露一圈紫边，看着像瑕疵。
        // 按 `.stack-item { margin-left }` 算出每个头像的绝对位置，不逐个用 ml：gpui 会把每段外边距先各自取整到整物理像素，
        // 几段同时跳 1px，胶囊就几像素一档地伸，散开只剩五六档、末尾还停一下再跳；绝对位置各自取整，头像错开一像素一步地挪。
        items.push(div().absolute().top_0().left(px(gap + k as f32 * step)).size(px(26.)).child(ui::face(&face, 26., 13., 2.))
            .child(dot.absolute().right(px(-1.)).bottom(px(-1.))));
    }
    let faces = div().relative().flex_none().w(px(items.len() as f32 * step)).h(px(26.)).children(items);
    let pill = div().flex().items_center().pl(px(10.)).pr(px(7.)).py(px(3.)).rounded_full()
        .bg(hsla(0., 0., 1., if open { 0.9 } else { crate::motion::lerp(0.5, 0.9, spread) })).border_1().border_color(rgba(0xffffffd9))
        .child(faces)
        .child(div().ml(px(6.)).child(icon("panel", 15., if open { rgb(0x7f74b4) } else { rgb(FAINT) })));
    div().id(id).relative().flex_none().cursor_pointer()
        .when(lit, |d| d.child(ui::ring_plate(3., 999., rgba(0xa598d829).into())))
        .child(pill)
        .on_hover(cx.listener(move |this, hovering: &bool, _, cx| { this.motion.set_hover(id, *hovering, 200.); cx.notify(); }))
        .on_click(cx.listener(move |this, _, window, cx| this.toggle_member_panel(conv_id.clone(), window, cx)))
}

// ---------------- Hub：载入、发送、停止、设置 ----------------

impl Hub {
    /// 输入框变了：草稿按会话存 prefs（成员会话照 room.rs 那份规则）。
    pub fn sync_draft(&mut self, cx: &mut Context<Self>) {
        if self.room.is_some() { return self.save_draft(cx); }
        let value = self.input.read(cx).value();
        let key = self.team.as_ref().map(|t| t.group.clone())
            .or_else(|| self.chat.as_ref().map(|c| c.conversation.clone()))
            .or_else(|| self.selected.clone());
        if let Some(key) = key { prefs::set(&format!("hub.draft.{key}"), &value); }
    }

    /// 输入框回车：按当前页分发（成员会话 / 团队对话 / 私聊群聊）。
    pub fn submit_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.room.is_some() { self.send_room(window, cx); }
        else if self.team.is_some() { self.send_team(window, cx); }
        else if self.chat.is_some() { self.send_chat(window, cx); }
    }

    /// 消息有变化才重排；换了会话才重设输入框（草稿按会话存 prefs）。
    pub fn sync_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { self.chat = None; return };
        if detail.project.is_some() { self.chat = None; return; }
        let room = detail.conversation.id.clone();
        let sig = signature(&detail, &self.runtimes);
        if self.chat.as_ref().is_some_and(|c| c.conversation == room && c.sig == sig) { return; }
        let rows = Rc::new(entries(&detail, &self.runtimes));
        let n = rows.len();
        let mut fresh = false;
        let mut chat = match self.chat.take() {
            Some(c) if c.conversation == room => c,
            _ => {
                fresh = true;
                let draft = prefs::get(&format!("hub.draft.{room}")).unwrap_or_default();
                self.input.update(cx, |s, cx| {
                    s.set_value(draft, window, cx);
                    s.set_placeholder(if detail.conversation.archived { "恢复会话后，可以继续记录。" } else { "写下你的需求、问题，或今天的想法…" }, window, cx);
                });
                Chat::new(&detail)
            }
        };
        chat.sig = sig;
        chat.entries = rows;
        chat.conversation = room;
        self.chat = Some(chat);
        let have = self.scroller.read(cx).item_count();
        // 换了会话就整列重排（旧的测量值对不上）；同一个会话里只追加 / 截断。
        if fresh { self.scroller.update(cx, |s, cx| s.reset(n, cx)); }
        else if n != have { self.scroller.update(cx, |s, cx| if n > have { s.append(n - have, cx); } else { s.reset(n, cx); }); }
        else if n > 0 { self.scroller.update(cx, |s, cx| s.remeasure_items(n - 1..n, cx)); }
    }

    pub fn toggle_tools(&mut self, cx: &mut Context<Self>) {
        if recently_closed_by_backdrop() { return; }
        if self.chat.as_ref().is_some_and(|c| base_agent(&c.settings_agent) == "hermes-win") { self.ensure_hermes_profiles(cx); }
        if let Some(chat) = self.chat.as_mut() {
            chat.select_open = None;
            chat.model_open = !chat.model_open;
            if chat.model_open { chat.discussion_open = false; }
        }
        cx.notify();
    }

    pub fn toggle_discussion_panel(&mut self, cx: &mut Context<Self>) {
        if recently_closed_by_backdrop() { return; }
        if let Some(chat) = self.chat.as_mut() {
            chat.discussion_open = !chat.discussion_open;
            if chat.discussion_open { chat.model_open = false; }
        }
        cx.notify();
    }

    pub fn pick_settings_agent(&mut self, agent: String, cx: &mut Context<Self>) {
        if base_agent(&agent) == "hermes-win" { self.ensure_hermes_profiles(cx); }
        if let Some(chat) = self.chat.as_mut() { chat.settings_agent = agent; }
        cx.notify();
    }

    pub fn toggle_participant(&mut self, agent: String, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.as_mut() {
            if let Some(ix) = chat.participants.iter().position(|p| *p == agent) { chat.participants.remove(ix); }
            else if chat.participants.len() < 5 { chat.participants.push(agent); }
            chat.save_discussion();
        }
        cx.notify();
    }

    pub fn set_rounds(&mut self, rounds: i64, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.as_mut() { chat.rounds = rounds; chat.save_discussion(); }
        cx.notify();
    }

    /// set_session_settings：只换模型或只换强度，另一项沿用最近一次要存的值（和网页里两个下拉各改一个一样）；排队一个个存。
    pub fn set_session_setting(&mut self, model: Option<Option<String>>, effort: Option<Option<String>>, cx: &mut Context<Self>) {
        let (Some(detail), Some(chat)) = (self.detail.clone(), self.chat.as_mut()) else { return };
        let agent = chat.settings_agent.clone();
        if agent.is_empty() || detail.conversation.archived { return; }
        let session = detail.sessions.iter().find(|s| s.agent_id == agent).cloned().unwrap_or_default();
        let (cur_m, cur_e) = match &chat.settings_last { Some((a, m, e)) if *a == agent => (m.clone(), e.clone()), _ => (session.model, session.reasoning_effort) };
        let (m, e) = (model.unwrap_or(cur_m), effort.unwrap_or(cur_e));
        chat.settings_last = Some((agent.clone(), m.clone(), e.clone()));
        chat.settings_queue.push_back(SettingsOp::Model { agent, model: m, effort: e });
        self.drain_settings(cx);
    }

    /// Hermes 这条会话用哪个 profile（set_session_profile）；也排在同一个队里。
    pub fn set_session_profile(&mut self, profile: Option<String>, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_mut() else { return };
        chat.settings_queue.push_back(SettingsOp::Profile { profile });
        self.drain_settings(cx);
    }

    /// 队里没在存的话取下一个去存；存完（成败都算）再取下一个，队空了保存中的标记才撤掉。
    fn drain_settings(&mut self, cx: &mut Context<Self>) {
        let (Some(detail), Some(chat)) = (self.detail.as_ref(), self.chat.as_mut()) else { return };
        if chat.settings_inflight { cx.notify(); return; }
        let Some(op) = chat.settings_queue.pop_front() else { chat.settings_last = None; cx.notify(); return };
        chat.settings_inflight = true;
        let id = detail.conversation.id.clone();
        let task = match &op {
            SettingsOp::Model { agent, model, effort } => invoke::<ConversationDetail>(cx, "set_session_settings",
                json!({ "id": id, "agentId": base_agent(agent), "model": model, "reasoningEffort": effort })),
            SettingsOp::Profile { profile } => invoke::<ConversationDetail>(cx, "set_session_profile", json!({ "id": id, "agentId": "hermes-win", "profile": profile })),
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(chat) = this.chat.as_mut() { chat.settings_inflight = false; }
                match result {
                    Ok(saved) => {
                        if let Some(detail) = this.detail.as_mut().filter(|d| d.conversation.id == saved.conversation.id) { detail.sessions = saved.sessions; }
                        if let SettingsOp::Profile { profile } = &op {
                            let text = match profile { Some(p) => format!("这个会话的 Hermes 改用 profile「{p}」，下一条消息起生效"), None => "这个会话的 Hermes 改用默认 profile，下一条消息起生效".into() };
                            this.toast(text, false, cx);
                        }
                    }
                    Err(e) => this.toast(e, true, cx),
                }
                this.drain_settings(cx);
            });
        }).detach();
    }

    /// 选 Hermes 时把 profile 列表取回来（模型栏里的 Hermes profile 一行用；main.ts 的 hermesProfileInfo）。
    fn ensure_hermes_profiles(&mut self, cx: &mut Context<Self>) {
        if self.services.hermes_profiles.is_some() { return; }
        let task = invoke::<crate::types::HermesProfiles>(cx, "hermes_profiles", json!({}));
        cx.spawn(async move |this, cx| {
            if let Ok(p) = task.await { let _ = this.update(cx, |this, cx| { this.services.hermes_profiles = Some(p); cx.notify(); }); }
        }).detach();
    }

    pub fn connect_member(&mut self, agent: String, cx: &mut Context<Self>) {
        let base = base_agent(&agent).to_string();
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{}", harness_key(&agent)), json!({}));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(snapshot) => {
                    let _ = this.update(cx, |this, cx| {
                        let name = this.global_name(&base);
                        this.adopt_runtime(&base, snapshot, cx);
                        this.toast(format!("{name} 原生接口已连接"), false, cx);
                    });
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    pub fn connect_discussion(&mut self, cx: &mut Context<Self>) {
        let (Some(detail), Some(chat)) = (self.detail.clone(), self.chat.clone()) else { return };
        for agent in chat.participants {
            if detail.conversation.members.contains(&agent) && self.runtimes.get(base_agent(&agent)).map_or(true, |s| s.connection != "connected") {
                self.connect_member(agent, cx);
            }
        }
    }

    /// 输入框回车：按当前页分发。
    pub fn send_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(detail), Some(chat)) = (self.detail.clone(), self.chat.clone()) else { return };
        if chat.sending || detail.conversation.archived { return; }
        let room = detail.conversation.id.clone();
        let text = self.input.read(cx).value().trim().to_string();
        let staged = self.staged_for(&room).to_vec();
        if text.is_empty() && staged.is_empty() { return; }
        if self.is_staging(&room) { return self.toast("附件还在保存中，稍等片刻再发送", true, cx); }
        if chat.saving() { return self.toast("模型设置正在保存，稍等片刻再发送", true, cx); }
        if too_long(&text) { return self.toast(format!("消息不能超过 {MAX_CHARS} 个字符"), true, cx); }
        if detail.conversation.kind == "direct" {
            let agent = detail.conversation.members.first().cloned().unwrap_or_default();
            if self.is_handed_off(&agent, &room) {
                let name = self.member_name(&agent);
                return self.toast(format!("这条会话已交给 {name} 的 CLI，收回到同席后才能发送"), true, cx);
            }
            // 没连接时按 Enter 存成本机草稿（main.ts 的 sendDirect 未连接分支）。
            if self.runtimes.get(base_agent(&agent)).map_or(true, |r| r.connection != "connected") { return self.save_chat_draft(window, cx); }
            if data::busy_in(self.runtimes.get(base_agent(&agent)), &room) && !data::runs_in(self.runtimes.get(base_agent(&agent)), &room).iter().any(|r| entry_busy(&r.record.status) && r.record.status != "cancelling") {
                return; // 正在取消：等停稳了再发
            }
            self.send_direct(agent, room, text, staged, window, cx);
        } else {
            self.start_discussion(room, text, staged, window, cx);
        }
    }

    fn send_direct(&mut self, agent: String, chat: String, text: String, staged: Vec<crate::attachments::StagedAttachment>, window: &mut Window, cx: &mut Context<Self>) {
        let base = base_agent(&agent).to_string();
        let runtime = self.runtimes.get(&base).cloned();
        let name = self.member_name(&agent);
        if runtime.as_ref().map_or(true, |r| r.connection != "connected") { return self.toast(format!("请先连接{name}"), true, cx); }
        let live = data::runs_in(runtime.as_ref(), &chat).iter().any(|r| entry_busy(&r.record.status) && r.record.status != "cancelling");
        if live { return self.steer_direct(agent, chat, text, staged, window, cx); }
        let content = crate::attachments::compose_message(&staged, &text);
        let message_id = message_id_for(&chat, &content);
        let send = invoke::<RunRecord>(cx, format!("send_{}_message", harness_key(&agent)),
            json!({ "conversationId": chat, "messageId": message_id, "content": content }));
        if let Some(c) = self.chat.as_mut() { c.sending = true; }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = send.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(c) = this.chat.as_mut() { c.sending = false; }
                match result {
                    Ok(_) => {
                        forget_message_id(&chat, &crate::attachments::compose_message(&staged, &text));
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::remove(&format!("hub.draft.{chat}"));
                        this.clear_sent_attachments(&chat, &staged);
                        this.reload_detail(cx);
                    }
                    Err(e) => this.toast(e, true, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    /// main.ts 的 steerReply：Codex、Claude 原生插话；其他成员先停下这次回复，停了再当新消息发。
    fn steer_direct(&mut self, agent: String, chat: String, text: String, staged: Vec<crate::attachments::StagedAttachment>, window: &mut Window, cx: &mut Context<Self>) {
        let base = base_agent(&agent).to_string();
        let name = self.member_name(&agent);
        if NATIVE_STEER.contains(&base.as_str()) {
            let content = crate::attachments::compose_message(&staged, &text);
            let task = invoke::<Message>(cx, "steer_agent_message",
                json!({ "agentId": base, "conversationId": chat, "messageId": message_id_for(&chat, &content), "content": content }));
            cx.spawn_in(window, async move |this, cx| {
                match task.await {
                    Ok(_) => {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.input.update(cx, |s, cx| s.set_value("", window, cx));
                            prefs::set(&format!("hub.draft.{chat}"), "");
                            this.clear_sent_attachments(&chat, &staged);
                            this.toast(format!("已插话，{name} 会在下一步采纳"), false, cx);
                            this.reload_detail(cx);
                        });
                    }
                    Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
                }
            }).detach();
            return;
        }
        if !WAITING.with(|w| w.borrow_mut().insert(chat.clone())) { return self.toast("正在停止上一条回复，停下后会发出", false, cx); }
        self.toast(format!("{name} 不支持中途插话，先停下这次回复再发出你的消息"), false, cx);
        let cancel = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": chat }));
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = cancel.await { WAITING.with(|w| w.borrow_mut().remove(&chat)); let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); return; }
            for _ in 0..100 {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let busy = this.update(cx, |this, _| data::busy_in(this.runtimes.get(&base), &chat)).unwrap_or(false);
                if !busy { WAITING.with(|w| w.borrow_mut().remove(&chat)); let _ = this.update_in(cx, |this, window, cx| this.send_chat(window, cx)); return; }
            }
            WAITING.with(|w| w.borrow_mut().remove(&chat));
            let _ = this.update(cx, |this, cx| this.toast(format!("{name} 还没停下，稍后再发"), true, cx));
        }).detach();
    }

    fn start_discussion(&mut self, room: String, text: String, staged: Vec<crate::attachments::StagedAttachment>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.clone() else { return };
        if chat.participants.len() < 2 { return self.toast("请至少选两位参与讨论的成员", true, cx); }
        let busy = chat.participants.iter().any(|id| self.runtimes.get(base_agent(id)).map_or(true, |s| s.connection != "connected" || data::busy_in(Some(s), &room)));
        if busy { return self.toast("请先连接二至五位参与成员，并等待当前回复或项目任务完成", true, cx); }
        if self.discussions_latest.as_ref().is_some_and(|j| j.conversation_id != room && matches!(j.status.as_str(), "running" | "cancelling")) {
            return self.toast("另一个群聊正在讨论，请等待或在该群停止。", true, cx);
        }
        let content = crate::attachments::compose_message(&staged, &text);
        let job = invoke::<Discussion>(cx, "start_discussion",
            json!({ "conversationId": room, "messageId": message_id_for(&room, &content), "content": content, "participants": chat.participants, "rounds": chat.rounds }));
        if let Some(c) = self.chat.as_mut() { c.sending = true; }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(c) = this.chat.as_mut() { c.sending = false; }
                match result {
                    Ok(job) => {
                        this.adopt_discussion(job, cx);
                        this.input.update(cx, |s, cx| s.set_value("", window, cx));
                        prefs::set(&format!("hub.draft.{room}"), "");
                        this.clear_sent_attachments(&room, &staged);
                        this.reload_detail(cx);
                    }
                    Err(e) => this.toast(e, true, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    pub fn stop_chat(&mut self, cx: &mut Context<Self>) {
        let (Some(detail), Some(chat)) = (self.detail.clone(), self.chat.clone()) else { return };
        let room = detail.conversation.id.clone();
        if detail.conversation.kind == "direct" {
            let agent = detail.conversation.members.first().cloned().unwrap_or_default();
            let task = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": room }));
            cx.spawn(async move |this, cx| {
                match task.await {
                    Ok(s) => { let _ = this.update(cx, |this, cx| { this.adopt_runtime(&base_agent(&agent), s, cx); cx.notify(); }); }
                    Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
                }
            }).detach();
            return;
        }
        let current = chat.discussion.clone().filter(|d| d.conversation_id == room).or_else(|| detail.discussions.first().cloned());
        let Some(job) = current else { return };
        let task = invoke::<Discussion>(cx, "cancel_discussion", json!({ "id": job.id }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(job) => { let _ = this.update(cx, |this, cx| this.adopt_discussion(job, cx)); }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    /// main.ts 的 saveMessage：存成 local_only 消息，再重取会话。
    pub fn save_chat_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        if detail.conversation.archived { return; }
        let room = detail.conversation.id.clone();
        let text = self.input.read(cx).value().trim().to_string();
        let staged = self.staged_for(&room).to_vec();
        if text.is_empty() && staged.is_empty() { return; }
        let content = crate::attachments::compose_message(&staged, &text);
        if self.is_staging(&room) { return self.toast("附件还在保存中，稍等片刻再保存", true, cx); }
        let task = invoke::<Message>(cx, "save_local_message",
            json!({ "conversationId": room, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }));
        cx.spawn_in(window, async move |this, cx| {
            match task.await {
                Ok(_) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::remove(&format!("hub.draft.{room}"));
                        this.clear_sent_attachments(&room, &staged);
                        this.toast("草稿已保存到本机，尚未发送给成员", false, cx);
                        this.reload_detail(cx);
                    });
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    /// 重新取一遍当前会话（落库后的正文、讨论轮次）。
    pub fn reload_detail(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_ref() else { return };
        let id = detail.conversation.id.clone();
        let task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": id }));
        cx.spawn(async move |this, cx| {
            let Ok(fresh) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_deref() == Some(fresh.conversation.id.as_str()) && this.room.is_none() {
                    this.detail = Some(fresh);
                    cx.notify();
                }
            });
        }).detach();
    }

    /// discussion-state：记下最近一次讨论；结束了重取会话把正文补上。
    pub fn adopt_discussion(&mut self, job: Discussion, cx: &mut Context<Self>) {
        if let Some(old) = &self.discussions_latest {
            if old.id == job.id && (job.updated_at < old.updated_at || job.turns.len() < old.turns.len()
                || (!matches!(old.status.as_str(), "running" | "cancelling") && matches!(job.status.as_str(), "running" | "cancelling"))
                || (old.status == "cancelling" && job.status == "running"))
            {
                return;
            }
            if old.id != job.id && job.created_at < old.created_at { return; }
        }
        self.discussions_latest = Some(job.clone());
        if let Some(detail) = &mut self.detail {
            if detail.conversation.id == job.conversation_id {
                detail.discussions.retain(|d| d.id != job.id);
                detail.discussions.insert(0, job.clone());
            }
        }
        let done = matches!(job.status.as_str(), "completed" | "interrupted" | "failed");
        if let Some(chat) = self.chat.as_mut() {
            if chat.conversation == job.conversation_id { chat.discussion = Some(job); }
        }
        cx.notify();
        if done { self.reload_detail(cx); self.refresh_list_via_window(false, cx); }
    }
}

// ---------------- 页面 ----------------

/// 页头标题（h1 + 7px 连接状态圆点 .connection-badge + 副标题）；窄屏（≤980）圆点隐藏，悬停显示文案。
pub fn title_with_badge(id: &'static str, title: impl Into<SharedString>, subtitle: impl Into<SharedString>, badge: Option<(bool, SharedString)>, narrow: bool) -> Stateful<Div> {
    div().id(id).flex().flex_col().min_w_0()
        .child(div().flex().items_center().min_w_0()
            .child(div().min_w_0().truncate().text_size(px(17.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(title.into()))
            .when_some(badge.filter(|_| !narrow), |d, (ok, tip)| d.child(ui::ringed_dot(7., if ok { rgb(0x4a9f7b) } else { rgb(0xc6c9d8) }, ok.then(|| (rgba(0x4a9f7b29).into(), 3.)))
                .id("conn-badge").ml(px(9.)).tooltip(ui::hover_tip(tip)))))
        .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x666d8c)).truncate().child(subtitle.into()))
}

/// 面板外的点击关掉面板（透明、不挡下面的点击；刚被它关掉的 300ms 内，打开面板的按钮不再响应）。
fn panel_backdrop(cx: &mut Context<Hub>) -> AnyElement {
    deferred(div().absolute().inset_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
        BACKDROP_CLOSED.with(|b| b.set(Some(Instant::now())));
        if let Some(chat) = this.chat.as_mut() { chat.model_open = false; chat.discussion_open = false; }
        cx.notify();
    }))).with_priority(1).into_any_element()
}

/// 私聊 / 群聊页（main.ts 的 renderConversationChat）。
pub fn page(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    hub.sync_chat(window, cx);
    let Some(detail) = hub.detail.clone() else { return div() };
    let Some(chat) = hub.chat.clone().filter(|c| c.conversation == detail.conversation.id) else { return div() };
    let conversation = detail.conversation.clone();
    let direct = conversation.kind == "direct";
    let roster: Vec<String> = conversation.members.clone();
    let agent = if direct { roster.first().cloned().unwrap_or_default() } else { String::new() };
    let base = base_agent(&agent).to_string();
    let runtime = hub.runtimes.get(&base).cloned();
    let connection = runtime.as_ref().map(|r| r.connection.clone()).unwrap_or_default();
    let name = hub.member_name(&agent);
    let handed = direct && hub.is_handed_off(&agent, &conversation.id);
    let mut subtitle = if direct {
        hub.agents.iter().find(|a| a.id == base).map(|a| a.subtitle.clone()).unwrap_or_default()
    } else {
        format!("{} 位成员 · 群聊讨论", roster.len())
    };
    if conversation.archived { subtitle.push_str(" · 已归档"); }

    // 连接状态圆点：私聊看这位成员，群聊看参与成员是否都连着。
    let badge_ok = if direct { connection == "connected" } else { roster.iter().filter(|a| a.as_str() != "albion-wsl").all(|a| hub.runtimes.get(base_agent(a)).is_some_and(|s| s.connection == "connected")) };
    let badge_tip: SharedString = if badge_ok { "已连接".into() } else if connection == "connecting" { "正在连接".into() } else { "未连接".into() };
    let rename_id = conversation.id.clone();
    let title = title_with_badge("chat-title", conversation.title.clone(), subtitle, Some((badge_ok, badge_tip)), narrow)
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
            if ev.click_count >= 2 { this.start_inline_rename(rename_id.clone(), window, cx); cx.stop_propagation(); }
        }));
    let heading = if direct {
        let face = hub.agent_face(&agent);
        div().flex().items_center().gap(px(13.)).child(ui::face(&face, 35., 11., 1.5)).child(title)
    } else {
        let face = match hub.conversation_face(&conversation.id) {
            Some(f) => ui::face(&f, 35., 11., 1.5),
            // 没自定义头像的群：头两位成员的头像叠放（.group-face）。
            None if roster.len() >= 2 => { let (a, b) = (hub.agent_face(&roster[0]), hub.agent_face(&roster[1])); ui::paired_group_face(&a, &b, 35.) }
            None => { let f = ui::face_of(None, &conversation.title); ui::face(&f, 35., 11., 1.5) }
        };
        let target = format!("conversation:{}", conversation.id);
        div().flex().items_center().gap(px(13.))
            .child(div().id("chat-avatar").cursor_pointer().tooltip(ui::hover_tip("换群聊头像")).child(face)
                .on_click(cx.listener(move |this, _, _, cx| this.open_avatar_picker(target.clone(), cx))))
            .child(title)
    };
    let stack = member_stack(hub, conversation.id.clone(), &roster, "chat-members", cx);
    // 页头按钮（.icon-button 34×34）：原生会话、在 CLI 中打开 / 收回到同席、打开客户端、会话操作。
    let cli = (direct && shows_cli_button(&base)).then(|| {
        let (agent, room) = (agent.clone(), conversation.id.clone());
        let tip = if handed { "收回到同席".to_string() } else { format!("在 CLI 中打开：在新终端里用 {name} 自己的 CLI 续上这条原生会话") };
        icon_button("chat-open-cli", "terminal").tooltip(ui::hover_tip(tip)).when(handed, |d| d.bg(rgba(0xffffffb3)))
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_cli(agent.clone(), room.clone(), window, cx)))
    });
    let open_client = (direct && shows_client_button(&agent)).then(|| {
        let agent = agent.clone();
        icon_button("chat-open-client", "external").tooltip(ui::hover_tip("打开这位成员自己的客户端"))
            .when(OPENING_CLIENT.with(|b| b.get()), |d| d.opacity(0.55))
            .on_click(cx.listener(move |this, _, _, cx| this.open_client(agent.clone(), cx)))
    });
    let cid_ns = conversation.id.clone();
    let cid_menu = conversation.id.clone();
    let actions = div().flex().items_center().gap(px(8.))
        .when(direct, |d| d.child(icon_button("chat-native-sessions", "history").tooltip(ui::hover_tip("原生会话：查看该成员自己的历史会话（只读，不会改动它）"))
            .on_click(cx.listener(move |this, _, window, cx| this.open_native_sessions(cid_ns.clone(), window, cx)))))
        .children(cli)
        .children(open_client)
        .child(stack)
        .child(icon_button("chat-menu", "more").tooltip(ui::hover_tip("会话操作")).on_click(cx.listener(move |this, _, window, cx| this.open_conversation_menu(cid_menu.clone(), window, cx))));
    let header = page_header(narrow, heading, actions);

    // 状态行（.milestone-note）：私聊才有；ready / busy 时隐藏，只在连接中、出错、已交给 CLI、没连接时显示。
    let busy = data::busy_in(runtime.as_ref(), &conversation.id);
    let live_status = data::runs_in(runtime.as_ref(), &conversation.id).iter().find(|r| entry_busy(&r.record.status)).map(|r| r.record.status.clone());
    let run_error = runtime.as_ref().and_then(|r| r.error.clone());
    let state = if handed { "away" } else if run_error.is_some() { "error" } else if busy { "busy" }
        else { match connection.as_str() { "connected" => "ready", "connecting" => "connecting", _ => "off" } };
    let note = (direct && !matches!(state, "ready" | "busy")).then(|| {
        let text = match state {
            "away" => format!("这条会话已交给 {name} 的 CLI，同席暂停使用；关闭 CLI 窗口或点“收回到同席”后继续。"),
            "error" => run_error.clone().unwrap_or_default(),
            "connecting" => format!("正在连接 {name}…"),
            _ => format!("{name} 未连接；连接后才能发送。"),
        };
        let dot = match state { "away" | "connecting" => rgb(0xb5873a), "error" => rgb(0xb0634f), _ => rgb(0xc6c9d8) };
        let connect_btn = (connection != "connected" && !handed).then(|| {
            let agent = agent.clone();
            small_button("chat-connect", format!("连接 {name}")).text_size(px(12.))
                .on_click(cx.listener(move |this, _, _, cx| this.connect_member(agent.clone(), cx)))
        });
        div().flex().items_center().gap(px(9.)).pl(px(4.)).pr(px(2.)).pt(px(2.)).pb(px(4.)).text_size(px(12.)).text_color(if state == "error" { rgb(0xb0634f) } else { rgb(MUTED) })
            .child(div().size(px(7.)).flex_none().rounded_full().bg(dot))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .when_some(connect_btn, |d, b| d.child(b))
    });

    // 头像与名字：成员、自己、以及记录里出现过的发送者。
    let mut faces: HashMap<String, Rc<Face>> = HashMap::new();
    for id in roster.iter() { faces.insert(id.clone(), hub.agent_face(id)); }
    faces.insert("user".into(), hub.own_face());
    let mut names: HashMap<String, String> = HashMap::new();
    for id in roster.iter() { names.insert(id.clone(), hub.member_name(id)); }
    names.insert("user".into(), "你".into());
    names.insert("hub".into(), "同席".into());
    let extra: Vec<String> = chat.entries.iter().map(|e| e.author.clone()).filter(|a| !names.contains_key(a)).collect();
    for id in extra {
        names.insert(id.clone(), hub.member_name(&id));
        faces.insert(id.clone(), hub.agent_face(&id));
    }

    let discussion = chat.discussion.clone().or_else(|| detail.discussions.first().cloned()).filter(|d| d.conversation_id == conversation.id);
    let another_busy = hub.discussions_latest.as_ref().is_some_and(|j| j.conversation_id != conversation.id && matches!(j.status.as_str(), "running" | "cancelling"));
    let participants_ready = chat.participants.len() >= 2
        && chat.participants.iter().all(|id| hub.runtimes.get(base_agent(id)).is_some_and(|s| s.connection == "connected" && !data::busy_in(Some(s), &conversation.id)));
    let discussion_busy = discussion.as_ref().is_some_and(|d| matches!(d.status.as_str(), "running" | "cancelling"));
    let connecting_members = roster.iter().any(|id| hub.runtimes.get(base_agent(id)).is_some_and(|s| s.connection == "connecting"));
    let disc_status = discussion.as_ref().map(|job| {
        let label = match job.status.as_str() {
            "running" => "讨论进行中",
            "cancelling" => "等待当前成员停止，后续发言已取消",
            "completed" => "讨论已完成",
            "interrupted" => "讨论已停止",
            _ => "讨论失败",
        };
        let active = job.turns.iter().find(|t| matches!(t.status.as_str(), "starting" | "running" | "cancelling"));
        let done = job.turns.iter().filter(|t| t.status == "completed").count();
        let step = active.map(|t| format!(" · 第 {} 轮 {}", t.round.unwrap_or(1), hub.member_name(&t.agent_id))).unwrap_or_default();
        let err = job.error.as_ref().map(|e| format!(" · {e}")).unwrap_or_default();
        format!("{label} · {done}/{} 次发言{step}{err}", job.participants.len() as i64 * job.rounds)
    }).unwrap_or_else(|| if another_busy { "另一个群聊正在讨论，请等待或在该群停止。".into() } else { "选择二至五位成员，按顺序共享群内发言。".into() });

    // 模型 / 思考强度面板要用的东西。
    let settings_agent = if roster.contains(&chat.settings_agent) { chat.settings_agent.clone() } else { roster.first().cloned().unwrap_or_default() };
    let session: Session = detail.sessions.iter().find(|s| s.agent_id == settings_agent).cloned().unwrap_or_default();
    let settings_runtime = hub.runtimes.get(base_agent(&settings_agent)).cloned();
    let connected = settings_runtime.as_ref().is_some_and(|r| r.connection == "connected");
    let models: Vec<ModelOption> = if connected { settings_runtime.as_ref().map(|r| r.models.clone()).unwrap_or_default() } else { Vec::new() };
    let default_model = settings_runtime.as_ref().and_then(|r| r.default_model.clone());
    let selected_model = session.model.clone().or(default_model.clone());
    let name_of = |id: &str| models.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| model_label(id));
    // 摘要胶囊上的模型文字（main.ts 的 paintToolChips）：没选＝「默认 · 默认模型名」，目录里没有的＝「… · 待验证」。
    let mut model_text = match (&session.model, &default_model) {
        (Some(id), _) if models.iter().any(|m| &m.id == id) => name_of(id),
        (Some(id), _) => format!("{} · 待验证", model_label(id)),
        (None, Some(d)) => format!("默认 · {}", name_of(d)),
        (None, None) => "默认".to_string(),
    };
    if model_text.chars().count() > 30 { model_text = model_text.chars().take(29).collect::<String>() + "…"; }
    let effort = selected_model.as_ref().and_then(|id| models.iter().find(|m| &m.id == id)).map(|m| m.efforts.clone()).unwrap_or_default();
    let effort_text = session.reasoning_effort.as_deref().map(effort_label).unwrap_or("默认").to_string();
    let who = if direct { String::new() } else { format!("{} · ", hub.member_name(&settings_agent)) };
    let chip = tool_chip("chat-model-chip", "模型", format!("{who}{model_text} · {effort_text}"), chat.model_open)
        .tooltip(ui::hover_tip("模型与思考强度"))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_tools(cx)));

    let rows = chat.entries.clone();
    let arrive = arrive_frames(hub, &conversation.id, rows.iter().map(|e| e.id.as_str()));
    let mut questions: HashMap<String, Vec<ChatQuestion>> = HashMap::new();
    for q in detail.chat_questions.iter() { questions.entry(q.message_id.clone()).or_default().push(q.clone()); }
    let ctx = Rc::new(RowCx { direct, conversation: conversation.id.clone(), faces, names, questions, hub: cx.weak_entity(), btn: hub.btn, btn_soft: hub.btn_soft, thumbs: hub.thumbs.clone(), disclosures: hub.motion.disclosures.clone(), now: hub.motion.now() });
    let empty = rows.is_empty();
    // Tauri 的普通私聊/群聊没有「回到最新」浮动按钮（只有成员会话的 agent_transcript 有），所以这里关掉。
    let list = MessageScroller::new("chat", hub.scroller.clone(), move |ix, _, cx| arrive_wrap(row(&rows[ix], ix, &ctx, cx), arrive.get(&rows[ix].id)))
        .jump_button(false).flex_1().min_h_0();

    // 欢迎页的 96px 圆形立绘：这位成员自己的头像是图就用它，否则用陪伴的（main.ts 的 portrait）。
    let hero_src: Option<ImageSource> = {
        let own = if direct { Some(hub.agent_face(&agent)) } else { None };
        let companion = hub.agent_face("albion-wsl");
        [own, Some(companion)].into_iter().flatten().find_map(|f| match &*f { ui::Face::Image(i) => Some(i.clone()), _ => None })
    };
    let welcome = {
        let text = if direct {
            if base == "albion-wsl" { "聊聊今天吧。".to_string() } else { format!("和 {name} 说点什么。") }
        } else if detail.project.is_some() { "说说这次要做什么。".to_string() } else { "抛个问题，大家一起想。".to_string() };
        let suggestions = (direct && base == "albion-wsl").then(|| {
            let mut col = div().flex().flex_col().items_start().gap(px(8.)).mt(px(4.));
            for (i, text) in ["记录今天的开发进展", "聊聊今天发生的事情"].into_iter().enumerate() {
                col = col.child(div().id(SharedString::from(format!("suggest-{i}"))).flex().items_center().gap(px(8.)).px(px(14.)).py(px(8.)).rounded(px(11.)).bg(rgba(0xffffff8c)).border_1().border_color(rgba(0xffffffd9))
                    .text_size(px(12.)).text_color(rgb(0x4b5373)).cursor_pointer().hover(|d| d.bg(rgba(0xffffffe6)))
                    .on_click(cx.listener(move |this, _, window, cx| this.input.update(cx, |s, cx| s.set_value(text, window, cx))))
                    .child(text).child(icon("arrow", 13., rgb(FAINT))));
            }
            col
        });
        div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap(px(10.))
            .children(hero_src.map(|src| div().relative().size(px(96.)).mb(px(2.)).rounded_full()
                // .albion-hero：白 .75 圈 5px、淡紫圈 6px（垫底的圆，见 ui::ring_plate）、下面一团淡紫影；图本身也要圆（GPUI 的 overflow 只裁方框）。
                .shadow(vec![BoxShadow { color: rgba(0x7e74be4d).into(), offset: point(px(0.), px(18.)), blur_radius: crate::ui::css_blur(44.), spread_radius: px(0.), inset: false }])
                .child(ui::ring_plate(6., 54., rgba(0xa598d840).into()))
                .child(ui::ring_plate(5., 53., rgba(0xffffffbf).into()))
                .child(img(src).size(px(96.)).rounded_full().object_fit(ObjectFit::Cover))))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(text))
            .children(suggestions)
    };

    // 输入区。
    let steering = busy && live_status.as_deref() != Some("cancelling") && live_status.is_some();
    let cancelling = live_status.as_deref() == Some("cancelling");
    let ready = if direct { connection == "connected" && !handed } else { participants_ready && !discussion_busy && !another_busy };
    let can_send = ready && !conversation.archived && !chat.sending && !cancelling && !chat.saving() && !hub.is_staging(&conversation.id);
    let steer_label = if steering { if NATIVE_STEER.contains(&base.as_str()) { "插话引导" } else { "停止并发送" } } else { "" };
    let send_label = if direct { if steer_label.is_empty() { format!("发送给 {name}") } else { steer_label.to_string() } }
        else if detail.project.is_some() { "发送给项目组".to_string() } else { "开始群聊".to_string() };
    let can_stop = if direct { live_status.is_some() } else { discussion_busy };
    let stop_label = if direct {
        if cancelling { "正在停止…" } else { "停止" }
    } else if discussion.as_ref().is_some_and(|d| d.status == "cancelling") { "正在停止…" } else { "停止讨论" };
    let primary = primary_button("chat-send", hub.btn, send_label, !can_send)
        .on_click(cx.listener(|this, _, window, cx| this.send_chat(window, cx)))
        .child(icon("arrow", 15., white()));
    let save = flat_button("chat-save", "保存草稿", !conversation.archived)
        .on_click(cx.listener(|this, _, window, cx| this.save_chat_draft(window, cx)));
    // 停止钮悬停底是淡红 rgba(180,71,58,.08)（theme.css）。
    let stop = can_stop.then(|| div().id("chat-stop").h(px(38.)).px(px(14.)).rounded(px(8.)).flex().items_center().gap(px(6.))
        .text_size(px(12.)).text_color(rgb(0xb4473a)).when(!cancelling, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xb4473a14)))).when(cancelling, |d| d.opacity(0.6))
        .tooltip(ui::hover_tip("停止当前回复（Esc）"))
        .on_click(cx.listener(|this, _, _, cx| this.stop_chat(cx)))
        .child(div().size(px(8.)).rounded(px(2.)).bg(rgb(0xb4473a))).child(stop_label));

    let conv_id_attach = conversation.id.clone();
    // .composer-actions { gap: 8px }（styles.css:231）
    let actions = div().flex().items_center().gap(px(8.))
        .child(crate::attachments::attach_button("chat-attach")
            .on_click(cx.listener(move |this, _, _, cx| this.pick_attachments_for_room(conv_id_attach.clone(), cx))))
        .when_some(stop, |d, b| d.child(b))
        .child(save)
        .child(primary);

    let discussion_chip = (!direct).then(|| {
        let count = chat.participants.len();
        let label = format!("{count} 人参与 · {} 轮{}", chat.rounds, if discussion_busy { " · 讨论中" } else { "" });
        tool_chip("chat-discussion-chip", "群聊", label, chat.discussion_open)
            .tooltip(ui::hover_tip("参与讨论的成员与轮次"))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_discussion_panel(cx)))
    });
    let tools = div().flex().items_center().gap(px(8.)).flex_1().min_w_0().child(chip).when_some(discussion_chip, |d, c| d.child(c));

    // 工具面板是盖在输入区上方的浮层（不撑开、不挤消息区），点外面关闭。
    let panel_open = chat.model_open || (!direct && chat.discussion_open);
    let panels = panel_open.then(|| {
        let inner = div().flex().flex_col().gap(px(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(chat.model_open, |d| d.child(model_panel(hub, &chat, &conversation.id, &roster, &settings_agent, direct, &models, default_model.as_deref(),
                &effort, &session, settings_runtime.as_ref(), conversation.archived, cx)))
            .when(!direct && chat.discussion_open, |d| d.child(discussion_panel(hub, &conversation.id, &roster, &chat.participants, chat.rounds, &disc_status, participants_ready, connecting_members, cx)));
        deferred(div().absolute().bottom(relative(1.)).left_0().right_0().pb(px(8.)).child(inner)).with_priority(2)
    });

    let tray = crate::attachments::composer_tray(hub, &conversation.id, &hub.thumbs, cx);
    let hub_paste = cx.weak_entity();
    let conv_id_paste = conversation.id.clone();
    let th = composer_h(hub, window, cx, ui::COMPOSER_MIN_H, 24.5);
    let textarea = Textarea::new(&hub.input).appearance(false).disabled(conversation.archived).h(px(th)).on_paste(move |clipboard, _window, cx| {
        let Some(hub) = hub_paste.upgrade() else { return false };
        let mut handled = false;
        let _ = hub.update(cx, |this, cx| {
            handled = this.paste_clipboard_for_room(conv_id_paste.clone(), clipboard, cx);
        });
        handled
    });
    let handle = composer_handle(hub, th, cx);
    let drop_room = conversation.id.clone();

    // 窗口窄了会话区左右内边距 20 → 25（styles.css 的 @media(max-width:980px)），输入框的负边距跟着走。
    let side = if narrow { 25. } else { 20. };
    // 群聊顶部的项目控制栏（#project-controls）：没绑目录时「选择项目目录 / 成员与会话」。
    let banner = (!direct).then(|| crate::team::project_controls(hub, &detail, discussion_busy, cx)).flatten();
    let composer = div().id("chat-composer").relative().flex_none().border_t_1().border_color(rgba(LINE)).mx(px(-side)).mb(px(-14.)).mt(px(6.))
        .px(px(24.)).pt(px(12.)).pb(px(14.)).flex().flex_col().gap(px(6.))
        .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| this.stage_external_paths_for_room(drop_room.clone(), paths.paths().to_vec(), cx)))
        .child(handle)
        .children(panels)
        .when_some(tray, |d, t| d.child(t))
        .child(div().h(px(th)).mb(px(8.)).mt(px(12.)).text_size(px(14.)).line_height(px(24.5)).text_color(rgb(0x3f444c))
            .child(textarea))
        .child(div().flex().items_center().gap(px(8.)).h(px(38.)).child(tools).child(actions));

    composer_drag_root(div().relative().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK)), cx)
        .child(header)
        .child(div().flex_1().min_h_0().flex().flex_col().px(px(side)).pt(px(12.)).pb(px(14.))
            .when_some(note, |d, n| d.child(n))
            .children(banner)
            .child(div().flex_1().min_h_0().flex().flex_col().px(px(8.)).py(px(18.))
                .child(if empty { welcome.into_any_element() } else { scroll_area(list.into_any_element(), cx).into_any_element() }))
            .child(composer))
        .when(panel_open, |d| d.child(panel_backdrop(cx)))
        .children(overlays(hub, window, cx))
}

/// 模型目录按提供商分组（model_select.ts 的 modelProviders）：（id，显示名，模型们）。
pub fn model_providers(models: &[ModelOption]) -> Vec<(String, String, Vec<ModelOption>)> {
    let mut out: Vec<(String, String, Vec<ModelOption>)> = Vec::new();
    for m in models {
        let id = m.provider_id.clone().unwrap_or_else(|| "__default__".into());
        let ix = match out.iter().position(|(i, ..)| *i == id) {
            Some(ix) => ix,
            None => { out.push((id.clone(), provider_label(&id), Vec::new())); out.len() - 1 }
        };
        if let Some(n) = m.provider_name.as_ref().filter(|n| !n.is_empty()) { out[ix].1 = n.clone(); }
        out[ix].2.push(m.clone());
    }
    out
}

fn provider_label(id: &str) -> String {
    if id == "__default__" { return "默认提供商".into(); }
    let mut out = String::new();
    let (mut prev_word, mut prev_sep) = (false, false);
    for c in id.chars() {
        if c == '_' || c == '-' { prev_sep = true; prev_word = false; continue; }
        if prev_sep { out.push(' '); prev_sep = false; }
        if !prev_word && c.is_alphanumeric() { out.extend(c.to_uppercase()); } else { out.push(c); }
        prev_word = c.is_alphanumeric();
    }
    out
}

/// 当前模型所在的提供商；没选（或目录里没有）取第一组。
pub fn selected_provider(models: &[ModelOption], model: Option<&str>) -> String {
    model.and_then(|id| models.iter().find(|m| m.id == id)).and_then(|m| m.provider_id.clone())
        .or_else(|| model_providers(models).first().map(|p| p.0.clone())).unwrap_or_else(|| "__default__".into())
}

/// 强度的完整清单（目录没给时 main.ts 取 effortLabels 的全部键）。
const ALL_EFFORTS: [&str; 9] = ["none", "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

/// DSH 的模型存成 JSON 数组（线路 + 模型），拆开用「 / 」连起来显示（project_brain_jobs.ts 的 modelText）。
pub fn model_label(id: &str) -> String { crate::brain_jobs::model_text(Some(id)) }

type SelectAction = Rc<dyn Fn(&mut Hub, &mut Context<Hub>)>;
fn act(f: impl Fn(&mut Hub, &mut Context<Hub>) + 'static) -> SelectAction { Rc::new(f) }

/// 模型浮层里的一个下拉（theme.css .live-settings label：上面 12px 小标题，下面 34 高、淡白底、8 圆角的框，右边 ⌄）。
/// 点开是盖在下面的选项列表，选完就关。
fn select_field(key: &'static str, title: &'static str, width: f32, text: String, open: bool, disabled: bool, options: Vec<(String, bool, SelectAction)>, cx: &mut Context<Hub>) -> Div {
    // 列表限高跟项数走：一项约 29.5px（dropdown_option 的 py6 + 12.5px 字），加 1px 间隙和浮层的 5px 上下内边距。
    // 原来写死 260 会让思考强度第 9 项（Ultra）掉到滚动区外，而 Tauri 是原生 <select>、一屏全列（v5 审图 24）。
    let list_max_h = (options.len() as f32 * 30.0 + 16.0).min(380.0);
    let mut list = div().flex().flex_col().gap(px(1.));
    let accent: Hsla = rgb(0x8b7ec8).into();
    for (i, (label, selected, act)) in options.into_iter().enumerate() {
        list = list.child(
            ui::dropdown_option(SharedString::from(format!("{key}-opt-{i}")), label, selected, accent)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(c) = this.chat.as_mut() { c.select_open = None; }
                    act(this, cx);
                    cx.notify();
                })),
        );
    }
    div().relative().w(px(width)).flex().flex_col().gap(px(5.))
        .child(div().pl(px(2.)).text_size(px(12.)).text_color(rgb(MUTED)).child(title))
        .child(div().id(SharedString::from(format!("{key}-select"))).h(px(34.)).px(px(10.)).rounded(px(8.)).flex().items_center().gap(px(8.)).bg(rgba(0xffffff73)).border_1().border_color(rgba(LINE))
            .text_size(px(13.)).text_color(rgb(0x4b5373)).when(!disabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffa6)))).when(disabled, |d| d.opacity(0.6))
            .on_click(cx.listener(move |this, _, _, cx| {
                if disabled { return; }
                if let Some(c) = this.chat.as_mut() { c.select_open = if c.select_open == Some(key) { None } else { Some(key) }; }
                cx.notify();
            }))
            .child(div().flex_1().min_w_0().truncate().child(text)).child(div().flex_none().text_size(px(12.)).text_color(rgb(FAINT)).child(if open { "⌃" } else { "⌄" })))
        .when(open, |d| d.child(ui::dropdown_overlay(SharedString::from(format!("{key}-list")), 56., width, list_max_h, list.into_any_element())))
}

/// 模型 / 思考强度浮层（main.ts 的 renderLiveSettings，theme.css 三列网格：设置哪位成员 / 提供商 + 模型 / Hermes profile + 思考强度 / 底栏）。
#[allow(clippy::too_many_arguments)]
fn model_panel(hub: &Hub, chat: &Chat, conv_id: &str, roster: &[String], settings_agent: &str, direct: bool, models: &[ModelOption], default_model: Option<&str>,
               efforts: &[String], session: &Session, runtime: Option<&RuntimeSnapshot>, archived: bool, cx: &mut Context<Hub>) -> Div {
    const COL: f32 = 208.; // (648 - 2 × 12) / 3
    const WIDE: f32 = 648.;
    let open = chat.select_open;
    let mut grid = div().flex().flex_wrap().gap(px(12.));
    if !direct && roster.len() > 1 {
        let options = roster.iter().map(|id| { let id2 = id.clone(); (hub.member_name(id), id == settings_agent, act(move |this, cx| this.pick_settings_agent(id2.clone(), cx))) }).collect();
        grid = grid.child(select_field("member", "设置哪位成员", WIDE, hub.member_name(settings_agent), open == Some("member"), false, options, cx));
    }
    // 提供商：目录里不止一家才出现；选哪家决定下面列哪些模型。
    let providers = model_providers(models);
    let picked = chat.provider_pick.get(settings_agent).cloned().unwrap_or_else(|| selected_provider(models, session.model.as_deref().or(default_model)));
    let multi = providers.len() > 1;
    if multi {
        let options = providers.iter().map(|(id, name, list)| {
            let (agent, pid, first) = (settings_agent.to_string(), id.clone(), list.first().map(|m| m.id.clone()));
            (name.clone(), *id == picked, act(move |this, cx| {
                if let Some(chat) = this.chat.as_mut() { chat.provider_pick.insert(agent.clone(), pid.clone()); }
                this.set_session_setting(Some(first.clone()), Some(None), cx);
            }))
        }).collect();
        let text = providers.iter().find(|p| p.0 == picked).map(|p| p.1.clone()).unwrap_or_default();
        grid = grid.child(select_field("provider", "提供商", COL, text, open == Some("provider"), archived, options, cx));
    }
    let default_name = default_model.map(|d| models.iter().find(|m| m.id == d).map(|m| m.name.clone()).unwrap_or_else(|| model_label(d)));
    let default_text = match default_name { Some(n) => format!("默认 · {n}"), None => "默认".to_string() };
    let mut options: Vec<(String, bool, SelectAction)> = vec![(default_text.clone(), session.model.is_none(), act(|this, cx| this.set_session_setting(Some(None), Some(None), cx)))];
    let shown: Vec<&ModelOption> = if multi { providers.iter().find(|p| p.0 == picked).map(|p| p.2.iter().collect()).unwrap_or_default() } else { models.iter().collect() };
    for model in shown {
        let (id, keep, agent, pid) = (model.id.clone(), model.efforts.clone(), settings_agent.to_string(), model.provider_id.clone());
        options.push((model.name.clone(), session.model.as_deref() == Some(model.id.as_str()), act(move |this, cx| {
            if let (Some(chat), Some(p)) = (this.chat.as_mut(), pid.clone()) { chat.provider_pick.insert(agent.clone(), p); }
            // 新模型不支持当前强度就退回默认（网页里重填强度下拉那一步）。
            let keep_effort = this.detail.as_ref().and_then(|d| d.sessions.iter().find(|s| s.agent_id == agent)).and_then(|s| s.reasoning_effort.clone())
                .filter(|e| keep.is_empty() || keep.contains(e));
            this.set_session_setting(Some(Some(id.clone())), Some(keep_effort), cx);
        })));
    }
    // 存着的模型目录里没有（没连接、或已下线）：照样列出来，标「待验证」。
    let unverified = session.model.as_ref().filter(|id| !models.iter().any(|m| &m.id == *id)).map(|id| format!("{} · 待验证", model_label(id)));
    if let Some(label) = &unverified { options.push((label.clone(), true, act(|_, _| {}))); }
    let model_text = unverified.clone().or_else(|| session.model.as_ref().map(|id| models.iter().find(|m| &m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| model_label(id)))).unwrap_or(default_text);
    grid = grid.child(select_field("model", "模型", if multi { 2. * COL + 12. } else { WIDE }, model_text, open == Some("model"), archived, options, cx));
    // Hermes 每条会话可以各用一个 profile；没选就跟随 Hermes 卡片上的默认。
    if base_agent(settings_agent) == "hermes-win" {
        if let Some(info) = hub.services.hermes_profiles.as_ref() {
            let mut names: Vec<String> = info.options.clone();
            if let Some(p) = session.profile.as_ref().filter(|p| !names.contains(p)) { names.push(p.clone()); }
            let default_profile = match &info.current { Some(c) => format!("默认 · {c}"), None => "默认".to_string() };
            let mut options: Vec<(String, bool, SelectAction)> = vec![(default_profile.clone(), session.profile.is_none(), act(|this, cx| this.set_session_profile(None, cx)))];
            for name in names { let n = name.clone(); options.push((name.clone(), session.profile.as_deref() == Some(name.as_str()), act(move |this, cx| this.set_session_profile(Some(n.clone()), cx)))); }
            let text = session.profile.clone().unwrap_or(default_profile);
            grid = grid.child(select_field("profile", "Hermes profile", COL, text, open == Some("profile"), archived, options, cx));
        }
    }
    let mut effort_options: Vec<String> = if efforts.is_empty() { ALL_EFFORTS.iter().map(|s| s.to_string()).collect() } else { efforts.to_vec() };
    // 「none」和「off」都叫「关闭思考」：只留第一个，不重复列。
    let mut seen = HashSet::new();
    effort_options.retain(|v| seen.insert(effort_label(v).to_string()));
    let mut options: Vec<(String, bool, SelectAction)> = vec![("默认".to_string(), session.reasoning_effort.is_none(), act(|this, cx| this.set_session_setting(None, Some(None), cx)))];
    for value in effort_options {
        let v = value.clone();
        options.push((effort_label(&value).to_string(), session.reasoning_effort.as_deref().map(effort_label) == Some(effort_label(&value)), act(move |this, cx| this.set_session_setting(None, Some(Some(v.clone())), cx))));
    }
    let effort_text = session.reasoning_effort.as_deref().map(effort_label).unwrap_or("默认").to_string();
    grid = grid.child(select_field("effort", "思考强度", COL, effort_text, open == Some("effort"), archived, options, cx));
    let connected = runtime.is_some_and(|r| r.connection == "connected");
    let connecting = runtime.is_some_and(|r| r.connection == "connecting");
    let busy = data::busy_in(runtime, conv_id);
    let status = if archived { "会话已归档，恢复后才能修改设置" } else if chat.saving() { "正在保存…" } else if busy { "下一条生效 · 当前回复保留原参数" }
        else if connected { "切换即保存 · 下一条消息生效" } else { "切换即保存 · 连接后应用" };
    // 底栏：上面一条细线；状态左、「连接并读取模型」「恢复默认」文字钮右。
    let foot = div().w(px(WIDE)).flex().items_center().gap(px(12.)).pt(px(8.)).border_t_1().border_color(rgba(LINE))
        .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(rgb(MUTED)).child(status))
        .when(!connected, |d| {
            let agent = settings_agent.to_string();
            d.child(small_button("settings-connect", if connecting { "连接中…" } else { "连接并读取模型" }).text_size(px(12.))
                .on_click(cx.listener(move |this, _, _, cx| if !connecting { this.connect_member(agent.clone(), cx) })))
        })
        .child(small_button("model-reset", "恢复默认").text_size(px(12.)).on_click(cx.listener(|this, _, _, cx| {
            if let Some(chat) = this.chat.as_mut() { let a = chat.settings_agent.clone(); chat.provider_pick.remove(&a); chat.select_open = None; }
            this.set_session_setting(Some(None), Some(None), cx)
        })));
    div().w(px(680.)).max_w(relative(1.)).rounded(px(16.)).px(px(16.)).pt(px(14.)).pb(px(10.)).bg(rgba(0xfbfbfffb)).border_1().border_color(rgba(0xffffffeb)).when(archived, |d| d.opacity(0.9))
        .shadow(vec![BoxShadow { color: rgba(0x5a60a024).into(), offset: point(px(0.), px(8.)), blur_radius: crate::ui::css_blur(24.), spread_radius: px(0.), inset: false }])
        .flex().flex_col().gap(px(12.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(grid).child(foot)
}

#[allow(clippy::too_many_arguments)]
fn discussion_panel(hub: &Hub, conv_id: &str, roster: &[String], participants: &[String], rounds: i64, status: &str, ready: bool, connecting: bool, cx: &mut Context<Hub>) -> Div {
    let mut chips = div().flex().items_center().flex_wrap().gap(px(6.));
    for (i, id) in roster.iter().enumerate() {
        chips = chips.child(option_chip(SharedString::from(format!("discussion-member-{i}")), hub.member_name(id), participants.contains(id))
            .on_click({ let id = id.clone(); cx.listener(move |this, _, _, cx| this.toggle_participant(id.clone(), cx)) }));
    }
    let mut round_chips = div().flex().items_center().gap(px(6.));
    for value in 1..=3 {
        round_chips = round_chips.child(option_chip(SharedString::from(format!("rounds-{value}")), format!("{value} 轮"), rounds == value)
            .on_click(cx.listener(move |this, _, _, cx| this.set_rounds(value, cx))));
    }
    let cid_modal = conv_id.to_string();
    div().rounded(px(16.)).px(px(16.)).py(px(14.)).bg(rgba(0xfbfbfffb)).border_1().border_color(rgba(0xffffffeb))
        .shadow(vec![BoxShadow { color: rgba(0x5a60a024).into(), offset: point(px(0.), px(8.)), blur_radius: crate::ui::css_blur(24.), spread_radius: px(0.), inset: false }])
        .flex().flex_col().gap(px(9.))
        .child(div().flex().items_center().gap(px(8.))
            .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child("参与讨论")).child(chips)
            .child(div().flex_1())
            .child(small_button("discussion-open-modal", "弹窗设置").on_click(cx.listener(move |this, _, window, cx| {
                if let Some(c) = this.chat.as_mut() { c.discussion_open = false; }
                this.open_group_discussion_modal(cid_modal.clone(), window, cx);
            }))))
        .child(div().flex().items_center().gap(px(8.))
            .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child("轮次")).child(round_chips)
            .child(div().flex_1())
            .child(secondary_button("discussion-connect", if ready { "参与成员已连接" } else if connecting { "正在连接…" } else { "连接参与成员" }, !ready && !connecting)
                .h(px(26.)).px(px(10.)).on_click(cx.listener(move |this, _, _, cx| if !connecting { this.connect_discussion(cx) }))))
        .child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(status.to_string()))
        .when(roster.iter().any(|a| a == "albion-wsl"), |d| d.child(div().text_size(px(11.)).text_color(rgb(FAINT)).child("陪伴暂只私聊，不参与群聊讨论。")))
}

// ---------------- 一条记录 ----------------

/// 画一行要用的、整页共用的东西。
pub struct RowCx {
    pub direct: bool,
    pub conversation: String,
    pub faces: HashMap<String, Rc<Face>>,
    pub names: HashMap<String, String>,
    pub questions: HashMap<String, Vec<ChatQuestion>>,
    pub hub: WeakEntity<Hub>,
    pub btn: Hsla,
    pub btn_soft: Hsla,
    pub thumbs: Entity<Thumbs>,
    pub disclosures: motion::DisclosureTracker,
    pub now: Instant,
}

/// .bubble：自己发的淡紫蓝渐变气泡（右），成员回复透明 / 淡白（左）。
pub fn bubble_style(own: bool, direct: bool, system: bool, btn_soft: Hsla) -> Div {
    let base = div().px(px(14.)).py(px(10.)).line_height(px(24.5)).text_size(px(14.));
    if own {
        // 你的消息也是扁平的：不要渐变和白描边，铺一层按钮色淡底（theme.css 第二轮扁平，--r-m 12）。
        base.border_1().border_color(rgba(0x00000000)).rounded(px(12.)).text_color(rgb(0x3f4762)).bg(btn_soft)
    } else if system {
        base.px(px(10.)).py(px(7.)).text_size(px(11.)).border_1().border_color(rgba(0x00000000)).rounded_tl(px(4.)).rounded_tr(px(16.)).rounded_br(px(16.)).rounded_bl(px(16.))
            .text_color(rgb(0x7e8a98)).bg(rgba(0xffffff42))
    } else if direct {
        base.px(px(2.)).border_1().border_color(rgba(0x00000000)).rounded_tl(px(4.)).rounded_tr(px(16.)).rounded_br(px(16.)).rounded_bl(px(16.)).text_color(rgb(0x39404f))
    } else {
        base.border_1().border_color(rgba(0x00000000)).rounded_tl(px(4.)).rounded_tr(px(16.)).rounded_br(px(16.)).rounded_bl(px(16.)).text_color(rgb(0x39404f)).bg(rgba(0xffffff4d))
    }
}

/// 消息附件卡：点一下在本机定位（reveal_file）；图片显示缩略图。
pub fn attachments_block(items: &[Attachment], thumbs: &Entity<Thumbs>, key: u64, cx: &mut App) -> Div {
    div().my(px(8.)).flex().flex_wrap().gap(px(8.)).children(items.iter().enumerate().map(|(i, a)| {
        let path = a.path.to_string_lossy().to_string();
        div().id(SharedString::from(format!("att-{key}-{i}"))).max_w(px(260.)).flex().items_center().gap(px(8.)).px(px(9.)).py(px(6.)).rounded(px(9.))
            .border_1().border_color(rgb(0xe2e7ee)).bg(rgb(0xf7f9fc)).text_color(rgb(0x617189)).cursor_pointer().hover(|d| d.border_color(rgb(0x8a7cff)))
            .tooltip(ui::hover_tip(path.clone()))
            .on_click(move |_, _, cx| md::reveal(path.clone(), cx))
            .child(match (a.image, a.image.then(|| thumb(thumbs, &a.path, cx)).flatten()) {
                (true, Some(t)) => img(t).size(px(34.)).rounded(px(4.)).object_fit(ObjectFit::Contain).into_any_element(),
                (true, None) => div().size(px(34.)).into_any_element(),
                _ => div().child("▤").into_any_element(),
            })
            .child(div().min_w_0().truncate().text_size(px(14.)).child(a.name.clone()))
            .child(div().text_size(px(10.)).text_color(rgb(0x95a1b2)).child(format!("{} KB", a.kb)))
    }))
}

/// chat_questions.ts 的 questionCard：内嵌在消息下面的问答卡；等待回答时有「回答」，延后模式再多一个「取消等待」。
pub fn question_card(q: &ChatQuestion, key: &str, btn: Hsla, hub: &WeakEntity<Hub>) -> Div {
    let pending = q.status == "pending";
    let label = if pending { "等待你的回答" }
        else if q.status == "cancelled" { "问题已取消" }
        else if q.delivery == "queued" { "回答已保存，等待成员继续" }
        else { "已回答" };
    let answer = q.answer.clone().filter(|_| !pending);
    let (qa, qc, hub_a, hub_c) = (q.clone(), q.clone(), hub.clone(), hub.clone());
    div().my(px(12.)).px(px(18.)).py(px(14.)).rounded(px(12.))
        // 等待回答的卡：按钮色 14% 叠在白 .45 上；其余白 .32。
        .bg(if pending { btn.opacity(0.14) } else { rgba(0xffffff52).into() })
        .flex().flex_col().gap(px(6.))
        .child(div().flex().items_center().gap(px(8.))
            .child(div().size(px(7.)).rounded_full().bg(if pending { btn } else { rgb(FAINT).into() }))
            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(MUTED)).child(label)))
        .child(Paragraph::new(vec![Span { text: q.prompt.clone(), kind: TextKind::Plain }], 14., 23.8, rgb(0x4b5373).into()))
        .when_some(q.error.clone(), |d, e| d.child(Paragraph::new(vec![Span { text: e, kind: TextKind::Plain }], 11., 18., rgb(0xb0634f).into())))
        .when(pending, |d| d.child(div().flex().items_center().gap(px(14.))
            .child(secondary_button(SharedString::from(format!("answer-{key}")), "回答", true).h(px(30.)).bg(rgba(0xffffff8c)).border_color(rgba(0x00000000))
                .on_click(move |_, window, cx| { let q = qa.clone(); let _ = hub_a.update(cx, |this, cx| this.open_answer(q, window, cx)); }))
            .when(q.mode == "deferred", |d| d.child(small_button(SharedString::from(format!("cancel-{key}")), "取消等待")
                .on_click(move |_, _, cx| { let q = qc.clone(); let _ = hub_c.update(cx, |this, cx| this.cancel_question(q, cx)); })))))
        .when_some(answer.filter(|_| !pending), |d, a| d.child(Paragraph::new(
            vec![Span { text: if a == IGNORED_ANSWER { "已忽略".to_string() } else { format!("你的回答：{a}") }, kind: TextKind::Plain }],
            12., 19., rgb(FAINT).into(),
        )))
}

fn date_label(ms: i64) -> String {
    use chrono::{Datelike, TimeZone};
    chrono::Local.timestamp_millis_opt(ms).single().map(|t| format!("{}月{}日", t.month(), t.day())).unwrap_or_default()
}

fn row(e: &Entry, ix: usize, c: &RowCx, cx: &mut App) -> AnyElement {
    let direct = c.direct;
    let own = !e.agent && e.author == "user";
    let busy = entry_busy(&e.status);
    let hub = &c.hub;
    let seq = ix as u64;
    let author = c.names.get(&e.author).cloned().unwrap_or_else(|| if e.author == "user" { "你".into() } else { e.author.clone() });
    let meta = div().flex().items_center().gap(px(10.)).mb(px(8.)).text_size(px(12.)).line_height(px(17.))
        .when(own, |d| d.justify_end())
        .child(div().font_weight(FontWeight::BOLD).text_color(rgb(0x394057)).child(author.clone()))
        .child(div().text_color(rgb(FAINT)).child(data::hm(e.at)));

    let qs = c.questions.get(e.message_id.as_deref().unwrap_or(""));
    // 回复里只有提问块、或等着回答的原生提问还没出字：不画空气泡 / 「正在等待回复…」。
    let question_only = !own && e.body.is_empty() && qs.is_some();
    let pending_native = qs.is_some_and(|v| v.iter().any(|q| q.status == "pending" && q.mode == "native"));
    let hide_bubble = question_only || (!own && pending_native && e.body.is_empty() && e.status == "streaming");

    let bubble_for = |text: &str, k: usize, cx: &mut App| -> AnyElement {
        let body: AnyElement = if own {
            Paragraph::new(vec![Span { text: text.to_string(), kind: TextKind::Plain }], 14., 24.5, rgb(0x3f4762).into()).into_any_element()
        } else {
            let mut links = md::Links { hub: hub.clone(), cx };
            md::render_styled(&md::parse(text), seq * 64 + k as u64, 14., 24.5, rgb(0x39404f).into(), md::Style::BUBBLE, Some(&mut links)).into_any_element()
        };
        bubble_style(own, direct, !e.agent && !own && e.author != "user", c.btn_soft).child(body).into_any_element()
    };

    // 私聊的思考与工具：按位置标记穿插显示；没有标记时「思考块 + 汇总工具 + 一个气泡」。群聊不画思考和工具。
    let flow = if direct && !own { data::flow_of(e) } else { None };
    let mut parts: Vec<AnyElement> = Vec::new();
    match &flow {
        Some(flow) => {
            let last = flow.len().saturating_sub(1);
            for (k, part) in flow.iter().enumerate() {
                match part.kind {
                    data::FlowKind::Thought => parts.push(thought_view(format!("{}:{k}", e.id), &part.text, busy && k == last, ix, false, hub, &c.disclosures, c.now, cx)),
                    data::FlowKind::Tool => if let Some(ev) = e.tools.iter().find(|t| t.event_id == part.text) { parts.push(tool_line(&e.id, ev, ix, false, hub, &c.disclosures, c.now, cx)); },
                    data::FlowKind::Text => parts.push(bubble_for(&part.text, k, cx)),
                    // main.ts：插话之前的回复留在原处，插话按你自己的消息画在后面，之后的回复在插话下面另起一条。
                    data::FlowKind::Steer => if let Some(s) = e.steers.get(&part.text) {
                        let own_meta = div().flex().items_center().justify_end().gap(px(10.)).mb(px(8.)).text_size(px(12.)).line_height(px(17.))
                            .child(div().font_weight(FontWeight::BOLD).text_color(rgb(0x394057)).child(c.names.get(&s.author).cloned().unwrap_or_else(|| "你".into())))
                            .child(div().text_color(rgb(FAINT)).child(data::hm(s.at)));
                        let said = bubble_style(true, direct, false, c.btn_soft)
                            .child(Paragraph::new(vec![Span { text: s.body.clone(), kind: TextKind::Plain }], 14., 24.5, rgb(0x3f4762).into()));
                        let sent = status_label(&s.status);
                        let sent = (!sent.is_empty()).then(|| div().flex().justify_end().items_center().gap(px(4.)).mt(px(7.)).text_size(px(12.))
                            .text_color(rgb(FAINT)).child(icon("check", 12., rgb(FAINT))).child(sent));
                        parts.push(div().w_full().mt(px(8.)).mb(px(16.)).pr(px(12.)).flex().justify_end()
                            .child(div().max_w(relative(0.78)).child(div().max_w(px(720.)).child(own_meta).child(said).children(sent)))
                            .into_any_element());
                        parts.push(div().flex().items_center().gap(px(10.)).mb(px(8.)).text_size(px(12.)).line_height(px(17.))
                            .child(div().font_weight(FontWeight::BOLD).text_color(rgb(0x394057)).child(author.clone()))
                            .child(div().text_color(rgb(FAINT)).child(data::hm(s.at)))
                            .into_any_element());
                        if k == last && busy && !hide_bubble { parts.push(bubble_for("正在等待回复…", k, cx)); }
                    },
                }
            }
            if flow.is_empty() && busy && !hide_bubble { parts.push(bubble_for("正在等待回复…", 0, cx)); }
        }
        None => {
            if direct && !own {
                let plain = data::plain_thought(&e.thought);
                if !plain.is_empty() { parts.push(thought_view(format!("{}:plain", e.id), &plain, busy, ix, false, hub, &c.disclosures, c.now, cx)); }
                if let Some(t) = tool_summary(&e.id, &loose_tools(e, None), ix, false, hub, &c.disclosures, c.now, cx) { parts.push(t); }
            }
            let empty_hint = if e.status == "streaming" { "正在等待回复…".to_string() }
                else if e.status == "interrupted" { "已停止，尚无回复内容。".to_string() }
                else if e.status == "failed" { e.error.clone().map(|err| format!("运行失败：{err}")).unwrap_or_else(|| "本次运行未产生回复内容。".into()) }
                else { "本次运行未产生回复内容。".to_string() };
            let text = if e.body.is_empty() && !own { empty_hint } else { e.body.clone() };
            if !hide_bubble && !text.is_empty() { parts.push(bubble_for(&text, 0, cx)); }
        }
    }
    let status = status_label(&e.status);
    // 投递状态行照 theme.css:566：12px、`--faint` = #7f86a3（styles.css:204 的 9px/#9ba3ae 已被 theme.css 盖掉）。
    let delivery = (!status.is_empty()).then(|| div().flex().items_center().gap(px(4.)).mt(px(7.)).text_size(px(12.))
        .text_color(rgb(FAINT)).when(own, |d| d.justify_end())
        .child(icon("check", 12., rgb(FAINT))).child(status));
    let attachments = (!e.attachments.is_empty()).then(|| attachments_block(&e.attachments, &c.thumbs, seq, cx));
    let system = !e.agent && !own && e.author != "user";
    let (pct, cap) = if !direct { if own { (0.72, 680.) } else { (0.86, 820.) } } else if own { (0.78, 720.) } else { (1.0, f32::MAX) };
    let col = div().flex_1().min_w_0().when(cap.is_finite() && cap < 10000., |d| d.max_w(px(cap)))
        // 回复还没出字就被插话：前面那段是空的，不画空抬头，插话之后的那条自带抬头。
        .when(!flow.as_ref().is_some_and(|f| f.first().is_some_and(|p| p.kind == data::FlowKind::Steer)), |d| d.child(meta))
        .children(parts)
        .when_some(attachments, |d, a| d.child(a))
        .when_some(delivery, |d, l| d.child(l))
        .children(qs.into_iter().flatten().enumerate().map(|(i, q)| question_card(q, &format!("{ix}-{i}"), c.btn, hub)));
    let face = c.faces.get(&e.author).cloned();
    let inner = div().flex().gap(px(10.)).max_w(relative(pct)).when(own, |d| d.flex_row_reverse())
        .when_some(face.filter(|_| !direct), |d, f| d.child(ui::face(&f, 35., 11., 1.5)))
        .child(col);
    // 右键菜单：复制整条 / 删除本机这一条（只有已落库的消息能删）。
    let target = e.message_id.clone().map(|id| MsgTarget { conversation: c.conversation.clone(), kind: "message", id, text: e.body.clone() });
    let hub_menu = hub.clone();
    let _ = system;
    let divider = (ix == 0).then(|| div().mb(px(25.)).flex().justify_center().text_size(px(12.)).text_color(rgb(FAINT)).child(date_label(e.at)));
    div().w_full().flex().flex_col().children(divider)
        .child(div().w_full().mb(px(16.)).flex().when(own, |d| d.justify_end().pr(px(12.))).child(inner)
            .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                if let Some(t) = target.clone() { let at = ev.position; let _ = hub_menu.update(cx, |this, cx| this.open_message_menu(t, at, window, cx)); }
            }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // 不能 use super::*：gpui 的 test 宏会盖掉标准 #[test]。
    use super::{model_label, model_providers, selected_provider, OverlayState, date_label, effort_label, entries, forget_message_id, loose_tools, message_id_for, shows_cli_button, shows_client_button, signature, status_label, too_long, MAX_CHARS};
    use crate::types::{Conversation, ConversationDetail, Message, RunRecord, RunSnapshot, RuntimeSnapshot};
    use std::collections::HashMap;

    fn detail(kind: &str, members: &[&str]) -> ConversationDetail {
        ConversationDetail {
            conversation: Conversation { id: "c".into(), kind: kind.into(), members: members.iter().map(|m| m.to_string()).collect(), updated_at: 5, ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn direct_timeline_joins_live_run_after_its_question() {
        let mut chat = detail("direct", &["claude-win"]);
        chat.messages = vec![Message { id: "u1".into(), sender_id: "user".into(), content: "问".into(), status: "completed".into(), created_at: 10, ..Default::default() }];
        let run = RunSnapshot {
            record: RunRecord { conversation_id: "c".into(), user_message_id: "u1".into(), assistant_message_id: "a1".into(), status: "running".into(), ..Default::default() },
            text: "答到一半".into(), ..Default::default()
        };
        let mut runtimes = HashMap::new();
        runtimes.insert("claude-win".to_string(), RuntimeSnapshot { runs: vec![run], ..Default::default() });
        let rows = entries(&chat, &runtimes);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].agent && rows[1].agent);
        assert_eq!(rows[1].body, "答到一半");
        assert_eq!(rows[1].author, "claude-win");
        let before = signature(&chat, &runtimes);
        runtimes.get_mut("claude-win").unwrap().runs[0].text.push_str("…");
        assert_ne!(before, signature(&chat, &runtimes));
    }

    #[test]
    fn group_timeline_merges_each_member_run_in_time_order() {
        let mut chat = detail("group", &["codex-win", "claude-win"]);
        chat.messages = vec![
            Message { id: "u1".into(), sender_id: "user".into(), content: "讨论".into(), status: "completed".into(), created_at: 10, ..Default::default() },
            Message { id: "a1".into(), sender_id: "codex-win".into(), content: "甲说".into(), status: "completed".into(), created_at: 20, thought: "想了".into(), ..Default::default() },
            // 讨论第二轮的回复已经在库里（边流式边落一条 streaming 消息）。
            Message { id: "a2".into(), sender_id: "claude-win".into(), content: "乙正在说".into(), status: "streaming".into(), created_at: 30, ..Default::default() },
        ];
        let live = RunSnapshot {
            record: RunRecord { conversation_id: "c".into(), user_message_id: "u1".into(), assistant_message_id: "a2".into(), status: "streaming".into(), ..Default::default() },
            text: "乙正在说".into(), thought: "乙在想".into(), ..Default::default()
        };
        let mut runtimes = HashMap::new();
        runtimes.insert("claude-win".to_string(), RuntimeSnapshot { runs: vec![live], ..Default::default() });
        let rows = entries(&chat, &runtimes);
        assert_eq!(rows.iter().map(|e| e.author.as_str()).collect::<Vec<_>>(), vec!["user", "codex-win", "claude-win"]);
        assert_eq!(rows[2].status, "streaming");
        assert_eq!(rows[2].thought, "乙在想");
        assert_eq!(rows[1].thought, "想了");
    }

    #[test]
    fn discussion_event_deserializes_camel_or_snake_fields() {
        let payload = serde_json::json!({
            "revision": 7,
            "discussion": {
                "id": "d1", "conversation_id": "c", "user_message_id": "u1",
                "participants": ["codex-win", "claude-win"], "rounds": 2, "status": "running",
                "created_at": 10, "updated_at": 20,
                "turns": [{ "agent_id": "codex-win", "status": "completed", "round": 1, "conversation_id": "c" }]
            }
        });
        let event: crate::types::DiscussionEvent = serde_json::from_value(payload).expect("discussion-state");
        assert_eq!(event.revision, 7);
        assert_eq!(event.discussion.id, "d1");
        assert_eq!(event.discussion.participants.len(), 2);
        assert_eq!(event.discussion.turns.len(), 1);
        assert_eq!(event.discussion.turns[0].round, Some(1));
    }

    #[test]
    fn starting_run_is_shown_as_streaming_so_no_empty_reply_hint() {
        let mut chat = detail("direct", &["claude-win"]);
        chat.messages = vec![Message { id: "u1".into(), sender_id: "user".into(), content: "问".into(), status: "completed".into(), created_at: 10, ..Default::default() }];
        for status in ["starting", "running", "cancelling"] {
            let run = RunSnapshot { record: RunRecord { conversation_id: "c".into(), user_message_id: "u1".into(), assistant_message_id: "a1".into(), status: status.into(), ..Default::default() }, ..Default::default() };
            let mut runtimes = HashMap::new();
            runtimes.insert("claude-win".to_string(), RuntimeSnapshot { runs: vec![run], ..Default::default() });
            assert_eq!(entries(&chat, &runtimes)[1].status, "streaming", "{status}");
        }
    }

    #[test]
    fn question_only_reply_has_empty_body() {
        let mut chat = detail("direct", &["claude-win"]);
        chat.messages = vec![Message { id: "a".into(), sender_id: "claude-win".into(), content: "```tongxi-question\n{\"question\":\"选哪个？\"}\n```".into(), status: "completed".into(), created_at: 1, ..Default::default() }];
        assert_eq!(entries(&chat, &HashMap::new())[0].body, "");
    }

    #[test]
    fn loose_tools_skip_the_ones_placed_in_the_flow() {
        use crate::{data::{self, Entry}, types::RunToolEvent};
        let tool = |id: &str| RunToolEvent { event_id: id.into(), ..Default::default() };
        let e = Entry { id: "m".into(), at: 0, agent: true, author: "a".into(), body: "好".into(), thought: "\x1b1:t1\x1f".into(), tools: vec![tool("t1"), tool("t2")], status: "completed".into(), error: None, message_id: None, attachments: vec![], steers: HashMap::new() };
        let flow = data::flow_of(&e).unwrap();
        assert_eq!(loose_tools(&e, Some(&flow)).iter().map(|t| t.event_id.as_str()).collect::<Vec<_>>(), vec!["t2"]);
        assert_eq!(loose_tools(&e, None).len(), 2);
    }

    #[test]
    fn cli_and_client_buttons_follow_the_whitelist() {
        assert!(shows_cli_button("claude-win") && !shows_cli_button("albion-wsl"));
        assert!(shows_client_button("codex-win") && shows_client_button("dsh-win") && !shows_client_button("albion-wsl") && !shows_client_button("opencode-win"));
    }

    #[test]
    fn retry_reuses_message_id_until_sent() {
        let first = message_id_for("room-x", "内容");
        assert_eq!(first, message_id_for("room-x", "内容"));
        assert_ne!(first, message_id_for("room-x", "别的内容"));
        forget_message_id("room-x", "内容");
        assert_ne!(first, message_id_for("room-x", "内容"));
        assert!(!too_long(&"字".repeat(MAX_CHARS)) && too_long(&"字".repeat(MAX_CHARS + 1)));
    }

    #[test]
    fn models_group_by_provider_and_pick_the_selected_one() {
        use crate::types::ModelOption;
        let m = |id: &str, p: Option<&str>, n: Option<&str>| ModelOption { id: id.into(), name: id.into(), provider_id: p.map(str::to_string), provider_name: n.map(str::to_string), ..Default::default() };
        let models = vec![m("a", Some("open_ai"), None), m("b", Some("anthropic-x"), Some("Anthropic")), m("c", Some("open_ai"), None), m("d", None, None)];
        let g = model_providers(&models);
        assert_eq!(g.iter().map(|p| (p.0.as_str(), p.1.as_str(), p.2.len())).collect::<Vec<_>>(),
            vec![("open_ai", "Open Ai", 2), ("anthropic-x", "Anthropic", 1), ("__default__", "默认提供商", 1)]);
        assert_eq!(selected_provider(&models, Some("b")), "anthropic-x");
        assert_eq!(selected_provider(&models, Some("没有的")), "open_ai");
        assert_eq!(selected_provider(&[], None), "__default__");
    }

    #[test]
    fn dsh_model_json_array_shows_joined_by_slash() {
        assert_eq!(model_label(r#"["magpie","commandcode/deepseek/deepseek-v4.1-flash"]"#), "magpie / commandcode/deepseek/deepseek-v4.1-flash");
        assert_eq!(model_label("haiku"), "haiku");
    }

    #[test]
    fn overlay_state_reports_open_overlays_for_esc() {
        let mut o = OverlayState::default();
        assert!(!o.any());
        o.reclaim = Some(("claude-win".into(), "c".into()));
        assert!(o.any());
        o.clear();
        assert!(!o.any());
    }

    #[test]
    fn date_divider_uses_month_day() {
        assert!(date_label(1_700_000_000_000).ends_with('日'));
    }

    #[test]
    fn labels_cover_delivery_and_effort() {
        assert_eq!(status_label("local_only"), "已保存到本机 · 尚未发送");
        assert_eq!(status_label("completed"), "回复完成 · 已保存");
        assert_eq!(status_label("nonsense"), "");
        assert_eq!(effort_label("xhigh"), "很高");
        assert_eq!(effort_label("max"), "最大");
        assert_eq!(effort_label("custom"), "custom");
    }
}
