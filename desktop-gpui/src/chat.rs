//! 私聊 / 群聊页：main.ts 的 renderConversationChat（聊天记录组装是 agentTimeline 的多成员版本），
//! 页头、消息列表、输入区、模型 / 思考强度与群聊讨论设置、发送 / 插话 / 停止 / 存草稿。
//! 数值取自 Chromium 计算样式（_tmp/gpui/ref/ref-direct.json）与 theme.css 里非 HUD 的那一套。

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use gpui_kit::{
    component::{input::Textarea, message_scroller::MessageScroller},
    prelude::FluentBuilder as _, *,
};
use serde_json::json;

use crate::{
    data::{self, entry_busy, Attachment, Entry},
    harness_key, md, prefs,
    snapshot::base_agent,
    text::{Kind as TextKind, Paragraph, Span},
    thumb,
    transport::invoke,
    types::{ChatQuestion, ConversationDetail, Discussion, Message, ModelOption, RunRecord, RunToolEvent, RuntimeSnapshot, Session},
    ui::{self, icon, page_header, primary_button, title_block, Face, INK, LINE},
    Hub, Thumbs,
};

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
    /// 展开着思考过程的条目。
    pub open_thoughts: HashSet<String>,
    /// 模型 / 思考强度面板、群聊设置面板。
    pub model_open: bool,
    pub discussion_open: bool,
    pub participants: Vec<String>,
    pub rounds: i64,
    /// 这个会话最近一次讨论（discussion-state 推送来的）。
    pub discussion: Option<Discussion>,
    /// 模型设置改的是哪位成员（群聊可切换）。
    pub settings_agent: String,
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
            open_thoughts: HashSet::new(),
            model_open: false,
            discussion_open: false,
            participants: gp.participants,
            rounds: gp.rounds as i64,
            discussion: None,
            settings_agent: members.first().cloned().unwrap_or_default(),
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

// ---------------- 记录组装 ----------------

fn tools_of(events: &[RunToolEvent]) -> Vec<RunToolEvent> {
    events.iter().filter(|e| !matches!(e.kind.as_str(), "userMessage" | "hookPrompt" | "plan" | "functionCallOutput")).cloned().collect()
}

const QUESTION_OPEN: &str = "```tongxi-question";

/// chat_questions.ts 的 visibleQuestionReply：提问块本身不画（卡片另有位置），流式里还没写完的那段也先藏起来。
pub fn strip_question_blocks(text: &str, streaming: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(QUESTION_OPEN) {
        out.push_str(&rest[..start]);
        let after = &rest[start + QUESTION_OPEN.len()..];
        match after.find("```") {
            Some(end) => {
                let block = &rest[start..start + QUESTION_OPEN.len() + end + 3];
                let valid = serde_json::from_str::<serde_json::Value>(after[..end].trim())
                    .ok().is_some_and(|v| v.get("question").is_some_and(|q| q.is_string()));
                if !valid { out.push_str(block); }
                rest = &after[end + 3..];
            }
            None => {
                if streaming { return out.trim_end().to_string(); }
                out.push_str(&rest[start..]);
                return out.trim_end().to_string();
            }
        }
    }
    out.push_str(rest);
    out.trim_end().to_string()
}

/// 聊天记录：存下的消息，加上各成员在这个会话里正在进行（或刚结束、还没落库）的那次运行。
/// 对应 agent_timeline.ts 的 agentTimeline；群聊里每个参与成员各有一条运行，按会话合到一起。
pub fn entries(detail: &ConversationDetail, runtimes: &HashMap<String, RuntimeSnapshot>) -> Vec<Entry> {
    let room = detail.conversation.id.as_str();
    let mut rows: Vec<Entry> = detail.messages.iter().map(|m| {
        let (body, attachments) = data::strip_attachments(&m.content);
        let body = if m.sender_id == "user" { body } else { strip_question_blocks(&body, m.status == "streaming") };
        Entry {
            id: format!("message:{}", m.id), at: m.created_at, agent: m.sender_id != "user", author: m.sender_id.clone(), body,
            thought: m.thought.clone(), tools: tools_of(&m.tool_events), status: m.status.clone(), error: None,
            message_id: Some(m.id.clone()), attachments,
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
            let body = strip_question_blocks(&body, run.record.status == "streaming");
            let entry = Entry {
                id: key, at, agent: true, author: agent.clone(), body, thought: run.thought.clone(), tools: tools_of(&run.tool_events),
                status: run.record.status.clone(), error: run.record.error.clone(),
                message_id: Some(run.record.assistant_message_id.clone()), attachments,
            };
            match saved { Some(i) => rows[i] = entry, None => rows.push(entry) }
        }
    }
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

/// 页内小按钮（.project-entry-actions > .secondary：透明底、11px #59618a）。
pub fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).px(px(10.)).py(px(4.)).rounded(px(8.)).text_size(px(11.)).text_color(rgb(0x59618a)).cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffffd9))).child(label.into())
}

/// 工具胶囊（.tool-chip）：999 圆角、4/9 内边距、白 .35 底、12px #4b5373，小标 11px 淡紫灰。
pub fn tool_chip(id: impl Into<ElementId>, label: &str, value: String, open: bool) -> Stateful<Div> {
    div().id(id).flex().items_center().gap(px(7.)).max_w(relative(0.72)).pl(px(10.)).pr(px(9.)).py(px(4.)).border_1().border_color(rgba(0x00000000)).rounded_full()
        .bg(if open { rgba(0xffffffeb) } else { rgba(0xffffff59) }).cursor_pointer().hover(|d| d.bg(rgba(0xffffffeb)))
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
pub fn member_stack(hub: &mut Hub, conv_id: String, roster: &[String], id: &'static str, cx: &mut Context<Hub>) -> Stateful<Div> {
    let open = hub.member_panel.open && hub.member_panel.conversation_id == conv_id;
    let mut items = Vec::new();
    for agent in roster.iter().take(5) {
        let face = hub.agent_face(agent);
        let online = hub.runtimes.get(base_agent(agent)).is_some_and(|s| s.connection == "connected");
        items.push(div().relative().ml(px(-7.)).child(ui::face(&face, 26., 13., 2.)).child(
            div().absolute().right(px(-1.)).bottom(px(-1.)).size(px(7.)).rounded_full()
                .bg(if online { rgb(0x7fc4a0) } else { rgb(0xc4c8d2) }).shadow(vec![ui::ring(white().into(), 2.)])));
    }
    div().id(id).flex().items_center().flex_none().pl(px(10.)).pr(px(7.)).py(px(3.)).rounded_full()
        .bg(if open { rgba(0xffffffeb) } else { rgba(0xffffff80) }).border_1().border_color(rgba(0xffffffd9)).cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffffe6))).children(items)
        .child(div().ml(px(6.)).child(icon("panel", 15., rgb(FAINT))))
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
                let name = self.member_name(&detail.conversation.members.first().cloned().unwrap_or_default());
                let direct = detail.conversation.kind == "direct";
                self.input.update(cx, |s, cx| {
                    s.set_value(draft, window, cx);
                    s.set_placeholder(if direct { format!("发消息给 {name}…") } else { "写下你的需求、问题，或今天的想法…".into() }, window, cx);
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
    }

    pub fn toggle_thought(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.as_mut() {
            if !chat.open_thoughts.remove(&id) { chat.open_thoughts.insert(id); }
        }
        cx.notify();
    }

    pub fn toggle_tools(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.as_mut() {
            chat.model_open = !chat.model_open;
            if chat.model_open { chat.discussion_open = false; }
        }
        cx.notify();
    }

    pub fn toggle_discussion_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.as_mut() {
            chat.discussion_open = !chat.discussion_open;
            if chat.discussion_open { chat.model_open = false; }
        }
        cx.notify();
    }

    pub fn pick_settings_agent(&mut self, agent: String, cx: &mut Context<Self>) {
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

    /// set_session_settings：只换模型或只换强度，另一项沿用当前值（和网页里两个下拉各改一个一样）。
    pub fn set_session_setting(&mut self, model: Option<Option<String>>, effort: Option<Option<String>>, cx: &mut Context<Self>) {
        let (Some(detail), Some(chat)) = (self.detail.clone(), self.chat.clone()) else { return };
        let agent = chat.settings_agent.clone();
        if agent.is_empty() { return; }
        let session = detail.sessions.iter().find(|s| s.agent_id == agent).cloned().unwrap_or_default();
        let next_model = model.unwrap_or(session.model.clone());
        let next_effort = effort.unwrap_or(session.reasoning_effort.clone());
        let id = detail.conversation.id.clone();
        let task = invoke::<ConversationDetail>(cx, "set_session_settings",
            json!({ "id": id, "agentId": base_agent(&agent), "model": next_model, "reasoningEffort": next_effort }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(saved) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(detail) = this.detail.as_mut().filter(|d| d.conversation.id == saved.conversation.id) { detail.sessions = saved.sessions; }
                        cx.notify();
                    });
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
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
        if detail.conversation.kind == "direct" {
            let agent = detail.conversation.members.first().cloned().unwrap_or_default();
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
        let send = invoke::<RunRecord>(cx, format!("send_{}_message", harness_key(&agent)),
            json!({ "conversationId": chat, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }));
        if let Some(c) = self.chat.as_mut() { c.sending = true; }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = send.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(c) = this.chat.as_mut() { c.sending = false; }
                match result {
                    Ok(_) => {
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::set(&format!("hub.draft.{chat}"), "");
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
                json!({ "agentId": base, "conversationId": chat, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }));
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
        self.toast(format!("{name} 不支持中途插话，先停下这次回复再发出你的消息"), false, cx);
        let cancel = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": chat }));
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = cancel.await { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); return; }
            for _ in 0..100 {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let busy = this.update(cx, |this, _| data::busy_in(this.runtimes.get(&base), &chat)).unwrap_or(false);
                if !busy { let _ = this.update_in(cx, |this, window, cx| this.send_chat(window, cx)); return; }
            }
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
            json!({ "conversationId": room, "messageId": uuid::Uuid::new_v4().to_string(), "content": content, "participants": chat.participants, "rounds": chat.rounds }));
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
        let task = invoke::<Message>(cx, "save_local_message",
            json!({ "conversationId": room, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }));
        cx.spawn_in(window, async move |this, cx| {
            match task.await {
                Ok(_) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::set(&format!("hub.draft.{room}"), "");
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
        if done { self.reload_detail(cx); }
    }
}

// ---------------- 页面 ----------------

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
    let mut subtitle = if direct {
        hub.agents.iter().find(|a| a.id == base).map(|a| a.subtitle.clone()).unwrap_or_default()
    } else {
        format!("{} 位成员 · 群聊讨论", roster.len())
    };
    if conversation.archived { subtitle.push_str(" · 已归档"); }

    let heading = if direct {
        let face = hub.agent_face(&agent);
        div().flex().items_center().gap(px(13.)).child(ui::face(&face, 35., 11., 1.5)).child(title_block(conversation.title.clone(), subtitle))
    } else {
        let face = match hub.conversation_face(&conversation.id) {
            Some(f) => ui::face(&f, 35., 11., 1.5),
            None => { let f = ui::face_of(None, &conversation.title); ui::face(&f, 35., 11., 1.5) }
        };
        div().flex().items_center().gap(px(13.)).child(face).child(title_block(conversation.title.clone(), subtitle))
    };
    let stack = member_stack(hub, conversation.id.clone(), &roster, "chat-members", cx);
    // 页头按钮（.icon-button 34×34）：原生会话、在 CLI 中打开、打开客户端、会话操作。
    let cli = {
        let (agent, room) = (agent.clone(), conversation.id.clone());
        icon_button("chat-open-cli", "terminal").on_click(cx.listener(move |_, _, _, cx| {
            let task = invoke::<serde_json::Value>(cx, "open_in_cli", json!({ "agentId": base_agent(&agent), "conversationId": room }));
            cx.spawn(async move |this, cx| if let Err(e) = task.await { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }).detach();
        }))
    };
    let open_client = {
        let agent = agent.clone();
        icon_button("chat-open-client", "external").on_click(cx.listener(move |_, _, _, cx| {
            let task = invoke::<String>(cx, "open_agent_client", json!({ "agentId": base_agent(&agent) }));
            cx.spawn(async move |this, cx| match task.await {
                Ok(msg) => { let _ = this.update(cx, |this, cx| this.toast(msg, false, cx)); }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }).detach();
        }))
    };
    let cid_ns = conversation.id.clone();
    let cid_menu = conversation.id.clone();
    let actions = div().flex().items_center().gap(px(8.))
        .when(direct, |d| d.child(icon_button("chat-native-sessions", "history")
            .on_click(cx.listener(move |this, _, window, cx| this.open_native_sessions(cid_ns.clone(), window, cx)))))
        .when(direct, |d| d.child(cli))
        .when(direct, |d| d.child(open_client))
        .child(stack)
        .child(icon_button("chat-menu", "more").on_click(cx.listener(move |this, _, window, cx| this.open_conversation_menu(cid_menu.clone(), window, cx))));
    let header = page_header(narrow, heading, actions);

    // 状态行（.milestone-note）：私聊才有；群聊的状态在讨论面板里。
    let busy = data::busy_in(runtime.as_ref(), &conversation.id);
    let live_status = data::runs_in(runtime.as_ref(), &conversation.id).iter().find(|r| entry_busy(&r.record.status)).map(|r| r.record.status.clone());
    let note = if direct {
        let text = if let Some(err) = runtime.as_ref().and_then(|r| r.error.clone()) {
            err
        } else if busy {
            match live_status.as_deref() {
                Some("starting") => "正在准备原生会话…".to_string(),
                Some("cancelling") => "等待原生停止确认…".to_string(),
                _ => format!("正在接收 {name} 回复… Esc 停止"),
            }
        } else {
            match connection.as_str() {
                "connected" if base == "albion-wsl" => format!("{name} 已连接。"),
                "connected" => format!("{name} 已连接；原生工具和问答可用。"),
                "connecting" => format!("正在连接 {name}…"),
                _ => format!("{name} 未连接；连接后才能发送。"),
            }
        };
        let dot = if runtime.as_ref().is_some_and(|r| r.error.is_some()) { rgb(0xb0634f) }
            else if busy || connection == "connected" { rgb(0x4a9f7b) }
            else if connection == "connecting" { rgb(0xb5873a) } else { rgb(0xc6c9d8) };
        let connect_btn = (connection != "connected").then(|| {
            let agent = agent.clone();
            secondary_button("chat-connect", format!("连接 {name}"), true).h(px(24.)).px(px(10.))
                .on_click(cx.listener(move |this, _, _, cx| this.connect_member(agent.clone(), cx)))
        });
        Some(div().flex().items_center().gap(px(9.)).pl(px(4.)).pr(px(2.)).pt(px(2.)).pb(px(4.)).text_size(px(12.)).text_color(rgb(MUTED))
            .child(div().size(px(7.)).flex_none().rounded_full().bg(dot)
                .when(busy || connection == "connected", |d| d.shadow(vec![ui::ring(rgba(0x4a9f7b29).into(), 3.)])))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .when_some(connect_btn, |d, b| d.child(b)))
    } else { None };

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
    let selected_model = session.model.clone().or(default_model);
    let mut model_text = selected_model.as_ref()
        .map(|id| models.iter().find(|m| &m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| id.clone()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if connected { "默认模型".into() } else { "未连接".into() });
    if model_text.chars().count() > 30 { model_text = model_text.chars().take(29).collect::<String>() + "…"; }
    let effort = selected_model.as_ref().and_then(|id| models.iter().find(|m| &m.id == id)).map(|m| m.efforts.clone()).unwrap_or_default();
    let effort_text = session.reasoning_effort.as_deref().map(effort_label).unwrap_or("默认").to_string();
    let who = if direct { String::new() } else { format!("{} · ", hub.member_name(&settings_agent)) };
    let chip = tool_chip("chat-model-chip", "模型", format!("{who}{model_text} · {effort_text}"), chat.model_open)
        .on_click(cx.listener(|this, _, _, cx| this.toggle_tools(cx)));

    let rows = chat.entries.clone();
    let open_thoughts = chat.open_thoughts.clone();
    let row_faces = faces.clone();
    let row_names = names.clone();
    let mut questions: HashMap<String, Vec<ChatQuestion>> = HashMap::new();
    for q in detail.chat_questions.iter() { questions.entry(q.message_id.clone()).or_default().push(q.clone()); }
    let thumbs = hub.thumbs.clone();
    let btn_soft = hub.btn_soft;
    let hub_weak = cx.weak_entity();
    let empty = rows.is_empty();
    let list = MessageScroller::new("chat", hub.scroller.clone(), move |ix, _, cx| {
        let e = &rows[ix];
        let own = !e.agent && e.author == "user";
        row(e, ix as u64, direct, own, row_faces.get(&e.author), &row_names, open_thoughts.contains(&e.id), questions.get(e.message_id.as_deref().unwrap_or("")), &thumbs, &hub_weak, btn_soft, cx)
    }).with_jump_button_label("回到最新 ↓").flex_1().min_h_0();

    let welcome = {
        let text = if direct {
            if base == "albion-wsl" { "聊聊今天吧。".to_string() } else { format!("和 {name} 说点什么。") }
        } else { "抛个问题，大家一起想。".to_string() };
        div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap(px(10.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(text))
            .child(div().text_size(px(12.)).text_color(rgb(0x878d96)).child(if direct { "私聊与群聊使用独立上下文。" } else { "你的话会按顺序交给参与成员。" }))
    };

    // 输入区。
    let ready = if direct { connection == "connected" } else { participants_ready && !discussion_busy && !another_busy };
    let can_send = ready && !conversation.archived && !chat.sending;
    let steer_label = if busy { if NATIVE_STEER.contains(&base.as_str()) { "插话引导" } else { "停止并发送" } } else { "" };
    let send_label = if direct { if steer_label.is_empty() { format!("发送给 {name}") } else { steer_label.to_string() } } else { "发送".to_string() };
    let can_stop = if direct { live_status.is_some() } else { discussion_busy };
    let stop_label = if direct {
        if live_status.as_deref() == Some("cancelling") { "正在停止…" } else { "停止" }
    } else if discussion.as_ref().is_some_and(|d| d.status == "cancelling") { "正在停止…" } else { "停止讨论" };
    let primary = primary_button("chat-send", hub.btn, send_label, !can_send)
        .on_click(cx.listener(|this, _, window, cx| this.send_chat(window, cx)))
        .when(can_send, |d| d.child(icon("arrow", 15., white())));
    let save = secondary_button("chat-save", "保存草稿", !conversation.archived)
        .on_click(cx.listener(|this, _, window, cx| this.save_chat_draft(window, cx)));
    let stop = can_stop.then(|| div().id("chat-stop").h(px(38.)).px(px(14.)).rounded(px(8.)).flex().items_center().gap(px(6.))
        .text_size(px(12.)).text_color(rgb(0xb4473a)).cursor_pointer().hover(|d| d.bg(rgba(0xffffff8c)))
        .on_click(cx.listener(|this, _, _, cx| this.stop_chat(cx)))
        .child(div().size(px(8.)).rounded(px(2.)).bg(rgb(0xb4473a))).child(stop_label));

    let conv_id_attach = conversation.id.clone();
    let actions = div().flex().items_center().gap(px(6.))
        .child(crate::attachments::attach_button("chat-attach")
            .on_click(cx.listener(move |this, _, _, cx| this.pick_attachments_for_room(conv_id_attach.clone(), cx))))
        .when_some(stop, |d, b| d.child(b))
        .child(save)
        .child(primary);

    let discussion_chip = (!direct).then(|| {
        let count = chat.participants.len();
        let label = format!("{count} 人参与 · {} 轮{}", chat.rounds, if discussion_busy { " · 讨论中" } else { "" });
        tool_chip("chat-discussion-chip", "群聊", label, chat.discussion_open)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_discussion_panel(cx)))
    });
    let tools = div().flex().items_center().gap(px(8.)).flex_1().min_w_0().child(chip).when_some(discussion_chip, |d, c| d.child(c));

    let panels = div().flex().flex_col().gap(px(8.))
        .when(chat.model_open, |d| d.child(model_panel(hub, &conversation.id, &roster, &settings_agent, direct, &models, selected_model.as_deref(),
            &effort, &session, settings_runtime.as_ref(), cx)))
        .when(!direct && chat.discussion_open, |d| d.child(discussion_panel(hub, &conversation.id, &roster, &chat.participants, chat.rounds, &disc_status, participants_ready, cx)));

    let tray = crate::attachments::composer_tray(hub, &conversation.id, &hub.thumbs, cx);
    let hub_paste = cx.weak_entity();
    let conv_id_paste = conversation.id.clone();
    let textarea = Textarea::new(&hub.input).appearance(false).h(px(28.5)).on_paste(move |clipboard, _window, cx| {
        let Some(hub) = hub_paste.upgrade() else { return false };
        let mut handled = false;
        let _ = hub.update(cx, |this, cx| {
            handled = this.paste_clipboard_for_room(conv_id_paste.clone(), clipboard, cx);
        });
        handled
    });

    // 窗口窄了会话区左右内边距 20 → 25（styles.css 的 @media(max-width:980px)），输入框的负边距跟着走。
    let side = if narrow { 25. } else { 20. };
    let composer = div().flex_none().border_t_1().border_color(rgba(LINE)).mx(px(-side)).mb(px(-14.)).mt(px(6.))
        .px(px(24.)).pt(px(12.)).pb(px(14.)).flex().flex_col().gap(px(6.))
        .child(panels)
        .when_some(tray, |d, t| d.child(t))
        .child(div().h(px(28.5)).mb(px(8.)).mt(px(2.)).text_size(px(14.)).line_height(px(24.5)).text_color(rgb(0x3f444c))
            .child(textarea))
        .child(div().flex().items_center().gap(px(8.)).h(px(38.)).child(tools).child(actions));

    div().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK))
        .child(header)
        .child(div().flex_1().min_h_0().flex().flex_col().px(px(side)).pt(px(12.)).pb(px(14.))
            .when_some(note, |d, n| d.child(n))
            .child(div().flex_1().min_h_0().flex().flex_col().px(px(8.)).py(px(18.))
                .child(if empty { welcome.into_any_element() } else { list.into_any_element() }))
            .child(composer))
}

/// 模型 / 思考强度（网页里是 #live-settings 浮层；这里放在输入区上方，展开时才占位）。
#[allow(clippy::too_many_arguments)]
fn model_panel(hub: &Hub, conv_id: &str, roster: &[String], settings_agent: &str, direct: bool, models: &[ModelOption], selected: Option<&str>,
               efforts: &[String], session: &Session, runtime: Option<&RuntimeSnapshot>, cx: &mut Context<Hub>) -> Div {
    let mut rows = div().flex().flex_col().gap(px(8.));
    if !direct && roster.len() > 1 {
        let mut chips = div().flex().items_center().flex_wrap().gap(px(6.));
        for (i, id) in roster.iter().enumerate() {
            chips = chips.child(option_chip(SharedString::from(format!("settings-agent-{i}")), hub.member_name(id), id == settings_agent)
                .on_click({ let id = id.clone(); cx.listener(move |this, _, _, cx| this.pick_settings_agent(id.clone(), cx)) }));
        }
        rows = rows.child(div().flex().items_center().gap(px(8.))
            .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child("设置哪位成员")).child(chips));
    }
    let mut model_chips = div().flex().items_center().flex_wrap().gap(px(6.))
        .child(option_chip("model-default", "默认".to_string(), session.model.is_none())
            .on_click(cx.listener(|this, _, _, cx| this.set_session_setting(Some(None), None, cx))));
    for (i, model) in models.iter().enumerate() {
        model_chips = model_chips.child(option_chip(SharedString::from(format!("model-{i}")), model.name.clone(), selected == Some(model.id.as_str()))
            .on_click({ let id = model.id.clone(); cx.listener(move |this, _, _, cx| this.set_session_setting(Some(Some(id.clone())), None, cx)) }));
    }
    rows = rows.child(div().flex().items_center().gap(px(8.))
        .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child("模型")).child(model_chips));
    let effort_options: Vec<String> = if efforts.is_empty() {
        ["none", "minimal", "low", "medium", "high", "xhigh", "max"].iter().map(|s| s.to_string()).collect()
    } else { efforts.to_vec() };
    let mut effort_chips = div().flex().items_center().flex_wrap().gap(px(6.))
        .child(option_chip("effort-default", "默认".to_string(), session.reasoning_effort.is_none())
            .on_click(cx.listener(|this, _, _, cx| this.set_session_setting(None, Some(None), cx))));
    for (i, value) in effort_options.iter().enumerate() {
        effort_chips = effort_chips.child(option_chip(SharedString::from(format!("effort-{i}")), effort_label(value).to_string(),
            session.reasoning_effort.as_deref() == Some(value.as_str()))
            .on_click({ let value = value.clone(); cx.listener(move |this, _, _, cx| this.set_session_setting(None, Some(Some(value.clone())), cx)) }));
    }
    rows = rows.child(div().flex().items_center().gap(px(8.))
        .child(div().flex_none().text_size(px(11.)).text_color(rgb(FAINT)).child("思考强度")).child(effort_chips));
    let connected = runtime.is_some_and(|r| r.connection == "connected");
    let status = if connected { "切换即保存 · 下一条消息生效" } else { "未连接；连接后可读取模型目录，设置会先存进本机会话。" };
    let (cid_modal, aid_modal) = (conv_id.to_string(), settings_agent.to_string());
    div().rounded(px(16.)).px(px(16.)).py(px(14.)).bg(rgba(0xfbfbfffb)).border_1().border_color(rgba(0xffffffeb))
        .shadow(vec![BoxShadow { color: rgba(0x5a60a024).into(), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false }])
        .flex().flex_col().gap(px(9.)).child(rows)
        .child(div().flex().items_center().gap(px(8.))
            .child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(status)).child(div().flex_1())
            .child(small_button("model-open-modal", "弹窗设置").on_click(cx.listener(move |this, _, window, cx| {
                if let Some(c) = this.chat.as_mut() { c.model_open = false; }
                this.open_session_model_modal(cid_modal.clone(), Some(aid_modal.clone()), window, cx);
            })))
            .when(!connected, |d| {
                let agent = settings_agent.to_string();
                d.child(secondary_button("settings-connect", "连接并读取模型", true).h(px(26.)).px(px(10.))
                    .on_click(cx.listener(move |this, _, _, cx| this.connect_member(agent.clone(), cx))))
            }))
}

#[allow(clippy::too_many_arguments)]
fn discussion_panel(hub: &Hub, conv_id: &str, roster: &[String], participants: &[String], rounds: i64, status: &str, ready: bool, cx: &mut Context<Hub>) -> Div {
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
        .shadow(vec![BoxShadow { color: rgba(0x5a60a024).into(), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false }])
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
            .child(secondary_button("discussion-connect", if ready { "参与成员已连接" } else { "连接参与成员" }, !ready)
                .h(px(26.)).px(px(10.)).on_click(cx.listener(|this, _, _, cx| this.connect_discussion(cx)))))
        .child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(status.to_string()))
}

// ---------------- 一条记录 ----------------

/// .bubble：自己发的淡紫蓝渐变气泡（右），成员回复透明 / 淡白（左）。
fn bubble_style(own: bool, direct: bool, system: bool, btn_soft: Hsla) -> Div {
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

fn attachments_block(items: &[Attachment], thumbs: &Entity<Thumbs>, cx: &mut App) -> Div {
    div().my(px(8.)).flex().flex_wrap().gap(px(8.)).children(items.iter().map(|a| {
        div().max_w(px(260.)).flex().items_center().gap(px(8.)).px(px(9.)).py(px(6.)).rounded(px(9.))
            .border_1().border_color(rgb(0xe2e7ee)).bg(rgb(0xf7f9fc)).text_color(rgb(0x617189))
            .child(match (a.image, a.image.then(|| thumb(thumbs, &a.path, cx)).flatten()) {
                (true, Some(t)) => img(t).size(px(34.)).rounded(px(4.)).object_fit(ObjectFit::Contain).into_any_element(),
                (true, None) => div().size(px(34.)).into_any_element(),
                _ => div().child("▤").into_any_element(),
            })
            .child(div().min_w_0().truncate().text_size(px(14.)).child(a.name.clone()))
            .child(div().text_size(px(10.)).text_color(rgb(0x95a1b2)).child(format!("{} KB", a.kb)))
    }))
}

#[allow(clippy::too_many_arguments)]
/// chat_questions.ts 的 questionCard：内嵌在消息下面的一张问答卡片（这里只展示状态与问题，回答仍需在手机上选）。
fn question_card(q: &ChatQuestion) -> Div {
    let pending = q.status == "pending";
    let label = if pending { "等待你的回答" }
        else if q.status == "cancelled" { "问题已取消" }
        else if q.delivery == "queued" { "回答已保存，等待成员继续" }
        else { "已回答" };
    let answer = q.answer.clone().filter(|_| !pending);
    div().mt(px(8.)).px(px(18.)).py(px(14.)).rounded(px(12.))
        .bg(if pending { rgba(0x8c84c22e) } else { rgba(0xffffff52) })
        .flex().flex_col().gap(px(6.))
        .child(div().flex().items_center().gap(px(7.))
            .child(div().size(px(7.)).rounded_full().bg(if pending { rgb(0x8c84c2) } else { rgb(FAINT) }))
            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(MUTED)).child(label)))
        .child(div().text_size(px(13.)).line_height(px(20.)).text_color(rgb(0x4b5373)).child(q.prompt.clone()))
        .when_some(q.error.clone(), |d, e| d.child(div().text_size(px(11.)).text_color(rgb(0xb0634f)).child(e)))
        .when_some(answer, |d, a| d.child(div().text_size(px(11.)).text_color(rgb(FAINT)).child(format!("你的回答：{a}"))))
}

#[allow(clippy::too_many_arguments)]
fn row(e: &Entry, ix: u64, direct: bool, own: bool, face: Option<&Rc<Face>>, names: &HashMap<String, String>, thought_open: bool,
       questions: Option<&Vec<ChatQuestion>>, thumbs: &Entity<Thumbs>, hub: &WeakEntity<Hub>, btn_soft: Hsla, cx: &mut App) -> AnyElement {
    let busy = entry_busy(&e.status);
    // 代码块要用一个稳定的元素 id：按行号取，和 room.rs 的哈希不同，但同样只求唯一。
    let seq = ix;
    let author = names.get(&e.author).cloned().unwrap_or_else(|| if e.author == "user" { "你".into() } else { e.author.clone() });
    let meta = div().flex().items_center().gap(px(10.)).mb(px(8.)).text_size(px(12.)).line_height(px(17.))
        .when(own, |d| d.justify_end())
        .child(div().font_weight(FontWeight::BOLD).text_color(rgb(0x394057)).child(author))
        .child(div().text_color(rgb(FAINT)).child(data::hm(e.at)));
    // 思考：收起时一行「已思考 / 思考中…」，点开看全文（.thought 的样式）。
    let thought = (!e.thought.trim().is_empty()).then(|| {
        let id = e.id.clone();
        let hub = hub.clone();
        let mut block = div().flex().flex_col().mt(px(8.)).mb(px(6.)).text_size(px(11.)).text_color(rgb(0x7b838d))
            .child(div().id(SharedString::from(format!("thought-{}", e.id))).flex().items_center().gap(px(6.)).px(px(8.)).py(px(3.))
                .rounded_full().bg(rgba(0xffffff61)).border_1().border_color(rgba(0xffffffa8)).cursor_pointer()
                .hover(|d| d.bg(rgba(0xffffffb3)))
                .on_click(move |_, _, cx| { let _ = hub.update(cx, |this, cx| this.toggle_thought(id.clone(), cx)); })
                .child(div().text_size(px(12.)).child(if thought_open { "⌄" } else { "›" }))
                .child(if busy { "思考中…" } else { "已思考" }));
        if thought_open {
            block = block.child(div().mt(px(6.)).px(px(11.)).py(px(9.)).rounded_tr(px(8.)).rounded_br(px(8.))
                .border_l_2().border_color(rgb(0xdfe2e6)).bg(rgba(0xffffff4d)).line_height(px(19.))
                .child(Paragraph::new(vec![Span { text: e.thought.clone(), kind: TextKind::Plain }], 11.5, 19., rgb(0x6a727c).into())));
        }
        block
    });
    // shortcut: 工具调用只汇总一行（tool_activity.ts 的逐条展开还没搬）。
    let tools = (!e.tools.is_empty()).then(|| div().flex().items_center().gap(px(6.)).my(px(6.)).px(px(8.)).py(px(4.))
        .rounded(px(7.)).bg(rgba(0xffffff4d)).text_size(px(11.)).text_color(rgb(0x7a8491))
        .child(format!("{} 次工具调用", e.tools.len())));
    let empty_hint = if e.status == "streaming" { "正在等待回复…".to_string() }
        else if e.status == "interrupted" { "已停止，尚无回复内容。".to_string() }
        else if e.status == "failed" { e.error.clone().map(|err| format!("运行失败：{err}")).unwrap_or_else(|| "本次运行未产生回复内容。".into()) }
        else { "本次运行未产生回复内容。".to_string() };
    let text = if e.body.is_empty() && !own { empty_hint } else { e.body.clone() };
    let body: AnyElement = if own {
        Paragraph::new(vec![Span { text, kind: TextKind::Plain }], 14., 24.5, rgb(0x3f4762).into()).into_any_element()
    } else if text.is_empty() {
        div().into_any_element()
    } else {
        md::render_with(&md::parse(&text), seq, 14., 24.5, rgb(0x39404f).into(), 10.).into_any_element()
    };
    let status = status_label(&e.status);
    let delivery = (!status.is_empty()).then(|| div().flex().items_center().gap(px(4.)).mt(px(7.)).text_size(px(12.))
        .text_color(rgb(FAINT)).when(own, |d| d.justify_end())
        .child(icon("check", 12., rgb(FAINT))).child(status));
    let attachments = (!e.attachments.is_empty()).then(|| attachments_block(&e.attachments, thumbs, cx));
    let system = !e.agent && !own && e.author != "user";
    let col = div().flex_1().min_w_0()
        .child(meta)
        .when_some(thought, |d, t| d.child(t))
        .when_some(tools, |d, t| d.child(t))
        .child(bubble_style(own, direct, system, btn_soft).child(body))
        .when_some(attachments, |d, a| d.child(a))
        .when_some(delivery, |d, l| d.child(l))
        .children(questions.into_iter().flatten().map(question_card));
    let width = if !direct { 0.86 } else if own { 0.78 } else { 1.0 };
    let inner = div().flex().gap(px(10.)).max_w(relative(width)).when(own, |d| d.flex_row_reverse())
        .when_some(face.filter(|_| !direct), |d, f| d.child(ui::face(f, 35., 11., 1.5)))
        .child(col);
    div().w_full().mb(px(16.)).flex().when(own, |d| d.justify_end()).child(inner).into_any_element()
}

#[cfg(test)]
mod tests {
    // 不能 use super::*：gpui 的 test 宏会盖掉标准 #[test]。
    use super::{effort_label, entries, signature, status_label, strip_question_blocks};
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
    fn question_blocks_are_hidden_but_bad_ones_kept() {
        let good = "回答完了\n```tongxi-question\n{\"question\":\"选哪个？\",\"options\":[\"a\"]}\n```\n尾巴";
        assert_eq!(strip_question_blocks(good, false), "回答完了\n\n尾巴");
        // 流式里还没写完的那段先藏起来，别把半个 JSON 画出来。
        assert_eq!(strip_question_blocks("半截\n```tongxi-question\n{\"question\":\"还没写完", true), "半截");
        // 不是合法提问块的代码块原样留着。
        assert!(strip_question_blocks("```tongxi-question\n不是 JSON\n```", false).contains("不是 JSON"));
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
    fn labels_cover_delivery_and_effort() {
        assert_eq!(status_label("local_only"), "已保存到本机 · 尚未发送");
        assert_eq!(status_label("completed"), "回复完成 · 已保存");
        assert_eq!(status_label("nonsense"), "");
        assert_eq!(effort_label("xhigh"), "很高");
        assert_eq!(effort_label("max"), "最大");
        assert_eq!(effort_label("custom"), "custom");
    }
}
