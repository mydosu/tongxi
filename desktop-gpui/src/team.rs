//! 团队对话页：main.ts 的 renderConversationChat（项目群）+ syncProjectTeamTimeline，
//! 记录照 project_ui.ts 的 projectTeamMessageHtml / relayHtml：主脑派活、成员交回串成一条接力线，
//! 你和成员的话照 .project-team-message 的气泡画。数值取自 ref-team.json 与 theme.css。

use std::{collections::HashMap, rc::Rc, time::Duration};

use gpui_kit::{
    component::{input::Textarea, message_scroller::MessageScroller},
    prelude::FluentBuilder as _, *,
};
use serde_json::json;

use crate::{
    chat::{member_stack, title_with_badge, FAINT, MUTED, NATIVE_STEER},
    data::{self, entry_busy, Attachment},
    harness_key, md, prefs,
    snapshot::base_agent,
    text::{Kind as TextKind, Paragraph, Span},
    transport::invoke,
    types::{ConversationDetail, Project, ProjectTeamMessage, RuntimeSnapshot},
    ui::{self, icon, page_header, primary_button, Face, INK, LINE},
    Hub, Thumbs,
};

/// 11px 节点颜色：淡紫（--lilac）、成功、提醒、失败、灰。
const LILAC: u32 = 0xa598d8;
const OK: u32 = 0x4a9f7b;
const WARN: u32 = 0xb5873a;
const ERR: u32 = 0xb0634f;
const GRAY: u32 = 0xc6c9d8;

/// 交回的结果：做完 / 被停下 / 失败。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone { Done, Stopped, Failed }

/// 接力线上的三种条目（project_ui.ts 的 relayHtml）。
#[derive(Clone, Debug, PartialEq)]
pub enum Relay {
    /// 「主脑 → 成员：正文」
    Handoff { to: String, text: String },
    /// 「成员 交回任务 x：做完…」
    Return { who: String, task: String, state: String, tone: Tone },
    /// 同席自己发的说明（按 Markdown 画）。
    Note { text: String },
}

/// 一条团队时间线记录。
#[derive(Clone, Debug)]
pub enum Item {
    Relay { id: String, at: i64, relay: Relay },
    /// kind：`team_message`（项目时间线记录）或 `message`（本机保存的草稿 / 已发消息）；delivery 是投递状态行。
    Message { id: String, at: i64, own: bool, system: bool, sender: Option<String>, author: String, body: String, attachments: Vec<Attachment>, kind: &'static str, delivery: String },
}

impl Item {
    pub fn id(&self) -> &str {
        match self { Item::Relay { id, .. } | Item::Message { id, .. } => id }
    }
    pub fn at(&self) -> i64 {
        match self { Item::Relay { at, .. } | Item::Message { at, .. } => *at }
    }
    pub fn is_relay(&self) -> bool { matches!(self, Item::Relay { .. }) }
}

/// 团队对话页的状态。
#[derive(Clone)]
pub struct Team {
    pub group: String,
    pub sig: String,
    pub items: Rc<Vec<Item>>,
    pub sending: bool,
}

pub fn tone_of(state: &str) -> Tone {
    if state.starts_with("做完") { Tone::Done } else if state.contains('停') { Tone::Stopped } else { Tone::Failed }
}

/// 从正文里认出派活 / 交回（原样照 project_ui.ts 的正则；先去掉附件块）。
pub fn relay_of(content: &str) -> Option<Relay> {
    let (text, _) = data::strip_attachments(content);
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("主脑 → ") {
        if let Some((to, body)) = rest.split_once('：') {
            return Some(Relay::Handoff { to: to.trim().to_string(), text: body.trim().to_string() });
        }
    }
    // ^(.+?) 交回任务 (\S+)：(.+)$
    if let Some((who, rest)) = text.split_once(" 交回任务 ") {
        if let Some((task, state)) = rest.split_once('：') {
            let task = task.trim();
            if !who.is_empty() && !task.is_empty() && !task.contains(char::is_whitespace) && !state.trim().is_empty() {
                return Some(Relay::Return { who: who.to_string(), task: task.to_string(), state: state.trim().to_string(), tone: tone_of(state.trim()) });
            }
        }
    }
    None
}

/// projectTeamMessages：先按会话过滤、按时间排；已经在聊天记录里显示过的本地消息不再重复画。
pub fn items(detail: &ConversationDetail, name: &dyn Fn(&str) -> String) -> Vec<Item> {
    let shown: std::collections::HashSet<&str> = detail.messages.iter().map(|m| m.id.as_str()).collect();
    let mut rows: Vec<Item> = detail.project_team_messages.iter()
        .filter(|m| m.conversation_id == detail.conversation.id)
        .filter(|m| !(m.kind == "user" && m.source_message_id.as_deref().is_some_and(|id| shown.contains(id))))
        .map(|m| item_of(m, name))
        .collect();
    // 本机保存的草稿 / 已发消息（detail.messages）也在这条时间线上，带「已保存到本机 · 尚未发送」这样的投递状态行。
    rows.extend(detail.messages.iter().map(|m| {
        let (body, attachments) = data::strip_attachments(&m.content);
        let own = m.sender_id == "user";
        Item::Message {
            id: format!("local:{}", m.id), at: m.created_at, own, system: false, sender: if own { None } else { Some(m.sender_id.clone()) },
            author: if own { "你".to_string() } else { name(&m.sender_id) }, body, attachments, kind: "message",
            delivery: crate::chat::status_label(&m.status).to_string(),
        }
    }));
    rows.sort_by(|a, b| a.at().cmp(&b.at()).then(a.id().cmp(b.id())));
    rows
}

fn item_of(m: &ProjectTeamMessage, name: &dyn Fn(&str) -> String) -> Item {
    let (body, attachments) = data::strip_attachments(&m.content);
    if m.kind == "system" && m.sender_agent.is_none() {
        let relay = relay_of(&m.content).unwrap_or(Relay::Note { text: body });
        return Item::Relay { id: m.id.clone(), at: m.created_at, relay };
    }
    let author = if m.kind == "user" { "你".to_string() } else { m.sender_agent.as_deref().map(name).unwrap_or_else(|| "同席".into()) };
    Item::Message {
        id: m.id.clone(), at: m.created_at, own: m.kind == "user", system: m.kind == "system",
        sender: if m.kind == "user" { None } else { m.sender_agent.clone() },
        author, body, attachments, kind: "team_message", delivery: String::new(),
    }
}

fn signature(detail: &ConversationDetail) -> String {
    let msgs = &detail.project_team_messages;
    format!("{}|{}|{}|{}|{}|{}",
        detail.conversation.id, msgs.len(),
        msgs.last().map(|m| m.id.as_str()).unwrap_or(""),
        msgs.last().map(|m| m.content.len()).unwrap_or(0),
        detail.messages.len(), detail.messages.last().map(|m| m.status.as_str()).unwrap_or(""))
}

impl Hub {
    /// 团队消息变了才重排；换会话时恢复那条会话的草稿。
    pub fn sync_team(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { self.team = None; return };
        if detail.project.is_none() || self.module.as_deref() != Some("team") { self.team = None; return; }
        let sig = signature(&detail);
        if self.team.as_ref().is_some_and(|t| t.group == detail.conversation.id && t.sig == sig) { return; }
        let rows = Rc::new(items(&detail, &|id| self.member_name(id)));
        let n = rows.len();
        let mut fresh = false;
        let mut team = match self.team.take() {
            Some(t) if t.group == detail.conversation.id => t,
            _ => {
                fresh = true;
                let draft = prefs::get(&format!("hub.draft.{}", detail.conversation.id)).unwrap_or_default();
                self.input.update(cx, |s, cx| {
                    s.set_value(draft, window, cx);
                    s.set_placeholder("说说要做什么…", window, cx);
                });
                Team { group: detail.conversation.id.clone(), sig: String::new(), items: Rc::new(Vec::new()), sending: false }
            }
        };
        team.sig = sig;
        team.items = rows;
        self.team = Some(team);
        let have = self.scroller.read(cx).item_count();
        if fresh { self.scroller.update(cx, |s, cx| s.reset(n, cx)); }
        else if n != have { self.scroller.update(cx, |s, cx| if n > have { s.append(n - have, cx); } else { s.reset(n, cx); }); }
    }

    /// 项目群里的「发送」：话交给主脑，发完打开主脑会话（和 main.ts 的 sendGroupMessage 一样）。
    pub fn send_team(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        let Some(team) = self.team.as_ref() else { return };
        if team.sending || detail.conversation.archived { return; }
        let text = self.input.read(cx).value().trim().to_string();
        let group = detail.conversation.id.clone();
        let Some(brain) = detail.project_agent_chats.iter().find(|c| c.agent_id.ends_with("-brain")).cloned() else {
            let leader = self.leader.clone();
            return self.toast(format!("项目里还没有能当{leader}的成员"), true, cx);
        };
        let seat = brain.agent_id.clone();
        let agent = base_agent(&seat).to_string();
        let chat = brain.conversation_id.clone();
        // Q-04：项目群里不能直接发附件（和正式版一致，附件要到 Leader 会话里发）；这里只发文字。
        if !self.staged_for(&group).is_empty() { let leader = self.leader.clone(); return self.toast(format!("附件请到{leader}会话里发"), true, cx); }
        let staged: Vec<crate::attachments::StagedAttachment> = Vec::new();
        if text.is_empty() { return; }
        if crate::chat::too_long(&text) { return self.toast(format!("消息不能超过 {} 个字符", crate::chat::MAX_CHARS), true, cx); }
        let runtime = self.runtimes.get(&agent).cloned();
        if runtime.as_ref().map_or(true, |r| r.connection != "connected") {
            let name = self.global_name(&agent);
            return self.toast(format!("请先连接{name}"), true, cx);
        }
        if data::runs_in(runtime.as_ref(), &chat).iter().any(|r| r.record.status == "cancelling") { return; } // 正在取消：等停稳了再发
        let live = data::runs_in(runtime.as_ref(), &chat).iter().any(|r| entry_busy(&r.record.status) && r.record.status != "cancelling");
        if live && !NATIVE_STEER.contains(&agent.as_str()) {
            let who = self.global_name(&agent);
            self.toast(format!("{who} 正在回复，先停下这次回复再发出你的消息"), false, cx);
            let cancel = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": chat }));
            cx.spawn_in(window, async move |this, cx| {
                if let Err(e) = cancel.await { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); return; }
                for _ in 0..100 {
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    let busy = this.update(cx, |this, _| data::busy_in(this.runtimes.get(&agent), &chat)).unwrap_or(false);
                    if !busy { let _ = this.update_in(cx, |this, window, cx| this.send_team(window, cx)); return; }
                }
                let _ = this.update(cx, |this, cx| { let l = this.leader.clone(); this.toast(format!("{l}还没停下，稍后再发"), true, cx) });
            }).detach();
            return;
        }
        let content = crate::attachments::compose_message(&staged, &text);
        let message_id = crate::chat::message_id_for(&chat, &content);
        let task = if live {
            invoke::<serde_json::Value>(cx, "steer_agent_message",
                json!({ "agentId": agent, "conversationId": chat, "messageId": message_id, "content": content }))
        } else {
            invoke::<serde_json::Value>(cx, format!("send_{}_message", harness_key(&agent)),
                json!({ "conversationId": chat, "messageId": message_id, "content": content }))
        };
        if let Some(t) = self.team.as_mut() { t.sending = true; }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(t) = this.team.as_mut() { t.sending = false; }
                match result {
                    Ok(_) => {
                        crate::chat::forget_message_id(&chat, &crate::attachments::compose_message(&staged, &text));
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::remove(&format!("hub.draft.{group}"));
                        this.reload_detail(cx);
                        this.select_module(group.clone(), seat.clone(), window, cx);
                    }
                    Err(e) => this.toast(e, true, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    /// 停掉主脑那条运行（cancel_<key>_run）；页面上没有这个按钮（正式版也没有），main.rs 的 HUD 停止入口用。
    pub fn stop_team(&mut self, agent: String, chat: String, cx: &mut Context<Self>) {
        let base = base_agent(&agent).to_string();
        let task = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": chat }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(snapshot) => { let _ = this.update(cx, |this, cx| { this.adopt_runtime(&base, snapshot, cx); cx.notify(); }); }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    /// 团队输入框存草稿：save_local_message（group 会话）。
    pub fn save_team_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        if detail.conversation.archived { return; }
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() { return; }
        let room = detail.conversation.id.clone();
        let task = invoke::<serde_json::Value>(cx, "save_local_message",
            json!({ "conversationId": room, "messageId": uuid::Uuid::new_v4().to_string(), "content": text }));
        cx.spawn_in(window, async move |this, cx| {
            match task.await {
                Ok(_) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::remove(&format!("hub.draft.{room}"));
                        this.toast("草稿已保存到本机，尚未发送给成员", false, cx);
                        this.reload_detail(cx);
                    });
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    pub fn connect_project_members(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        for agent in detail.conversation.members.iter().filter(|a| a.as_str() != "albion-wsl") {
            if self.runtimes.get(base_agent(agent)).map_or(true, |s| s.connection != "connected") {
                self.connect_member(agent.clone(), cx);
            }
        }
    }

    /// 开发摘要开关（set_project_summary）：只影响这个项目，从之后的消息起生效。
    pub fn toggle_project_summary(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        let Some(project) = detail.project.clone() else { return };
        let enabled = !project.summary_enabled;
        let task = invoke::<Project>(cx, "set_project_summary", json!({ "projectId": project.id, "enabled": enabled }));
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(saved) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(detail) = this.detail.as_mut().filter(|d| d.project.as_ref().is_some_and(|p| p.id == saved.id)) {
                            detail.project = Some(saved);
                        }
                        let text = if enabled { "该项目开发摘要已共享 · 从之后的消息开始生效" } else { "该项目开发摘要已停止共享" };
                        this.toast(text, false, cx);
                    });
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }
}

/// 项目控制栏（main.ts 的 #project-controls，群聊和项目群都有）：项目名（加粗深色）+ 按条件显示的按钮。
/// 没绑目录：「选择项目目录」「成员与会话」；绑好了只剩「连接项目成员」（紫底），成员都连着就整条收起（.quiet）。
pub fn project_controls(hub: &Hub, detail: &ConversationDetail, discussion_busy: bool, cx: &mut Context<Hub>) -> Option<Div> {
    let conversation = &detail.conversation;
    let group = conversation.id.clone();
    let project = detail.project.clone();
    let members: Vec<String> = conversation.members.iter().filter(|a| a.as_str() != "albion-wsl").cloned().collect();
    let all_connected = !members.is_empty() && members.iter().all(|a| hub.runtimes.get(base_agent(a)).is_some_and(|s| s.connection == "connected"));
    let connecting = members.iter().any(|a| hub.runtimes.get(base_agent(a)).is_some_and(|s| s.connection == "connecting"));
    if project.is_some() && all_connected && !connecting { return None; }
    // 一位成员也能做项目：同一成员多开的会话就是多位成员；至少要有一位 Windows 成员。
    const WINDOWS: [&str; 6] = ["codex-win", "hermes-win", "dsh-win", "claude-win", "opencode-win", "antigravity-win"];
    let eligible = conversation.members.iter().any(|a| WINDOWS.contains(&base_agent(a)));
    let usable = eligible && !discussion_busy && !conversation.archived;
    let title = match &project { Some(p) => p.name.clone(), None if eligible => "还没绑定项目目录".into(), None => "项目协作至少需要一位 Windows 成员".into() };
    // .project-entry-actions > .secondary：透明底、12px #59618a、5/11 内边距、悬停淡白。
    let flat = |id: &'static str, label: &'static str, enabled: bool| div().id(id).px(px(11.)).py(px(5.)).rounded(px(8.)).text_size(px(12.)).text_color(rgb(0x59618a))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffd9)))).when(!enabled, |d| d.opacity(0.55)).child(label);
    let actions = div().flex().items_center().flex_wrap().justify_end().gap(px(4.));
    let actions = if project.is_some() {
        let btn = hub.btn;
        actions.child(div().id("connect-project-members").px(px(11.)).py(px(5.)).rounded(px(8.)).text_size(px(12.)).text_color(white()).bg(btn)
            .when(!connecting, |d| d.cursor_pointer().hover(|d| d.bg(hsla(btn.h, btn.s, (btn.l - 0.06).max(0.), 1.)))).when(connecting || conversation.archived, |d| d.opacity(0.55))
            .on_click(cx.listener(move |this, _, _, cx| if !connecting { this.connect_project_members(cx) }))
            .child(if connecting { "正在连接成员…" } else { "连接项目成员" }))
    } else {
        let (group_bind, group_cfg) = (group.clone(), group.clone());
        actions
            .child(flat("bind-project", "选择项目目录", usable).on_click(cx.listener(move |this, _, window, cx| if usable { this.open_project_binding(group_bind.clone(), window, cx) })))
            .child(flat("project-configure", "成员与会话", true).on_click(cx.listener(move |this, _, window, cx| this.open_member_panel(group_cfg.clone(), window, cx))))
    };
    let tip = project.as_ref().map(|p| format!("项目目录：{}", p.root.trim_start_matches(r"\\?\")));
    Some(div().flex().items_center().justify_between().gap(px(14.)).pl(px(16.)).pr(px(8.)).py(px(8.)).mb(px(2.)).rounded(px(12.))
        .child(div().id("project-title").min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).when_some(tip, |d, t| d.tooltip(ui::hover_tip(t))).child(title))
        .child(actions))
}

// ---------------- 页面 ----------------

/// 团队对话页。
pub fn page(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    hub.sync_team(window, cx);
    let Some(detail) = hub.detail.clone() else { return div() };
    let Some(team) = hub.team.clone().filter(|t| t.group == detail.conversation.id) else { return div() };
    let conversation = detail.conversation.clone();
    let group = conversation.id.clone();
    let roster: Vec<String> = conversation.members.clone();
    let leader = hub.leader.clone();
    let project_chats = detail.project_agent_chats.clone();
    let mut subtitle = format!("项目群 · {} 个成员会话", project_chats.iter().filter(|c| !c.agent_id.ends_with("-brain")).count());
    if conversation.archived { subtitle.push_str(" · 已归档"); }

    let face = match hub.conversation_face(&group) {
        Some(f) => ui::face(&f, 35., 11., 1.5),
        None if roster.len() >= 2 => { let (a, b) = (hub.agent_face(&roster[0]), hub.agent_face(&roster[1])); ui::paired_group_face(&a, &b, 35.) }
        None => { let f = ui::face_of(None, &conversation.title); ui::face(&f, 35., 11., 1.5) }
    };
    // 项目成员（陪伴不算）都连着才是绿点；页头标题旁的 7px 连接状态圆点。
    let members: Vec<String> = roster.iter().filter(|a| a.as_str() != "albion-wsl").cloned().collect();
    let all_connected = !members.is_empty() && members.iter().all(|a| hub.runtimes.get(base_agent(a)).is_some_and(|s| s.connection == "connected"));
    let any_connecting = members.iter().any(|a| hub.runtimes.get(base_agent(a)).is_some_and(|s| s.connection == "connecting"));
    let badge_tip: SharedString = if all_connected { "项目成员已连接".into() } else if any_connecting { "正在连接项目成员".into() } else { "项目成员未全部连接".into() };
    let (rename_id, avatar_target) = (group.clone(), format!("conversation:{group}"));
    let title = title_with_badge("team-title", conversation.title.clone(), subtitle, Some((all_connected, badge_tip)), narrow)
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
            if ev.click_count >= 2 { this.start_inline_rename(rename_id.clone(), window, cx); cx.stop_propagation(); }
        }));
    let heading = div().flex().items_center().gap(px(13.))
        .child(div().id("team-avatar").cursor_pointer().tooltip(ui::hover_tip("换群聊头像")).child(face)
            .on_click(cx.listener(move |this, _, _, cx| this.open_avatar_picker(avatar_target.clone(), cx))))
        .child(title);
    let stack = member_stack(hub, group.clone(), &roster, "team-members", cx);
    let group_more = group.clone();
    let more = crate::chat::icon_button("team-more", "more").tooltip(ui::hover_tip("会话操作"))
        .on_click(cx.listener(move |this, _, window, cx| this.open_conversation_menu(group_more.clone(), window, cx)));
    let header = page_header(narrow, heading, div().flex().items_center().gap(px(8.)).child(stack).child(more));

    let controls = project_controls(hub, &detail, false, cx);

    // 头像与名字：成员、自己、记录里出现过的发送者。
    let mut faces: HashMap<String, Rc<Face>> = HashMap::new();
    for id in roster.iter() { faces.insert(id.clone(), hub.agent_face(id)); }
    faces.insert("user".into(), hub.own_face());
    let senders: Vec<String> = team.items.iter().filter_map(|i| match i {
        Item::Message { sender: Some(s), .. } if !faces.contains_key(s) => Some(s.clone()),
        _ => None,
    }).collect();
    for id in senders { faces.insert(id.clone(), hub.agent_face(&id)); }
    let rows = team.items.clone();
    let empty = rows.is_empty();
    let arrive = crate::chat::arrive_frames(hub, &group, rows.iter().map(|i| i.id()));
    let tc = Rc::new(TeamCx { faces, leader: leader.clone(), thumbs: hub.thumbs.clone(), btn_soft: hub.btn_soft, hub: cx.weak_entity(), group: group.clone() });
    // Tauri 的团队对话没有「回到最新」浮动按钮（只有成员会话的 agent_transcript 有），所以这里关掉。
    let list = MessageScroller::new("team", hub.scroller.clone(), move |ix, _, cx| crate::chat::arrive_wrap(item_row(&rows, ix, &tc, cx), arrive.get(rows[ix].id())))
        .jump_button(false).flex_1().min_h_0();

    // 项目群里的话交给主脑，发送钮没有停止钮（正式版也没有）；停止在主脑会话里。
    let brain = project_chats.iter().find(|c| c.agent_id.ends_with("-brain")).cloned();
    let brain_cancelling = brain.as_ref().is_some_and(|b| data::runs_in(hub.runtimes.get(base_agent(&b.agent_id)), &b.conversation_id).iter().any(|r| r.record.status == "cancelling"));
    let can_send = !members.is_empty() && !team.sending && !conversation.archived && !brain_cancelling;
    let send = primary_button("team-send", hub.btn, if team.sending { "发送中…" } else { "发送" }, !can_send)
        .on_click(cx.listener(|this, _, window, cx| this.send_team(window, cx)));
    let save = crate::chat::flat_button("team-save", "保存草稿", !conversation.archived)
        .on_click(cx.listener(|this, _, window, cx| this.save_team_draft(window, cx)));
    // 附件：项目群自己的那份（发送时会被拦下，提示去 Leader 会话里发）。
    let tray = crate::attachments::composer_tray(hub, &group, &hub.thumbs, cx);
    let hub_paste = cx.weak_entity();
    let (group_paste, group_attach, group_drop) = (group.clone(), group.clone(), group.clone());
    let th = crate::chat::composer_h(hub, window, cx, ui::COMPOSER_MIN_H, 24.5);
    let textarea = Textarea::new(&hub.input).appearance(false).disabled(conversation.archived).h(px(th)).on_paste(move |clipboard, _window, cx| {
        let Some(hub) = hub_paste.upgrade() else { return false };
        let mut handled = false;
        let _ = hub.update(cx, |this, cx| { handled = this.paste_clipboard_for_room(group_paste.clone(), clipboard, cx); });
        handled
    });
    let handle = crate::chat::composer_handle(hub, th, cx);
    let attach = crate::attachments::attach_button("team-attach")
        .on_click(cx.listener(move |this, _, _, cx| this.pick_attachments_for_room(group_attach.clone(), cx)));
    let side = if narrow { 25. } else { 20. };
    let composer = div().id("team-composer").relative().flex_none().border_t_1().border_color(rgba(LINE)).mx(px(-side)).mb(px(-14.)).mt(px(6.))
        .px(px(24.)).pt(px(12.)).pb(px(14.)).flex().flex_col().gap(px(6.))
        .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| this.stage_external_paths_for_room(group_drop.clone(), paths.paths().to_vec(), cx)))
        .child(handle)
        .when_some(tray, |d, t| d.child(t))
        .child(div().h(px(th)).mb(px(8.)).mt(px(12.)).text_size(px(14.)).line_height(px(24.5)).text_color(rgb(0x3f444c))
            .child(textarea))
        .child(div().flex().items_center().gap(px(8.)).h(px(38.)).child(div().flex_1())
            .child(div().flex().items_center().gap(px(6.)).child(attach).child(save).child(send)));

    let welcome = div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap(px(10.))
        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child("说说这次要做什么。"))
        .child(div().text_size(px(12.)).text_color(rgb(0x878d96)).child("这里只看主脑和成员的进展摘要；细节在各自的会话里。"));

    crate::chat::composer_drag_root(div().relative().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK)), cx)
        .child(header)
        .child(div().flex_1().min_h_0().flex().flex_col().px(px(side)).pt(px(12.)).pb(px(14.))
            .when_some(controls, |d, c| d.child(c))
            .child(div().flex_1().min_h_0().flex().flex_col().px(px(8.)).py(px(18.))
                .child(if empty { welcome.into_any_element() } else { crate::chat::scroll_area(list.into_any_element(), cx).into_any_element() }))
            .child(composer))
        .children(crate::chat::overlays(hub, window, cx))
}

// ---------------- 一条记录 ----------------

/// 整页共用的东西。
struct TeamCx { faces: HashMap<String, Rc<Face>>, leader: String, thumbs: Entity<Thumbs>, btn_soft: Hsla, hub: WeakEntity<Hub>, group: String }

fn item_row(items: &Rc<Vec<Item>>, ix: usize, c: &TeamCx, cx: &mut App) -> AnyElement {
    let first = !ix.checked_sub(1).is_some_and(|i| items[i].is_relay());
    let last = !items.get(ix + 1).is_some_and(|i| i.is_relay());
    match &items[ix] {
        Item::Relay { id, at, relay } => {
            let text = match relay {
                Relay::Handoff { to, text } => format!("{} → {to}：{text}", c.leader),
                Relay::Return { who, task, state, .. } => format!("{who} 交回任务 {task}：{state}"),
                Relay::Note { text } => text.clone(),
            };
            let target = crate::chat::MsgTarget { conversation: c.group.clone(), kind: "team_message", id: id.clone(), text };
            let hub = c.hub.clone();
            div().w_full().child(relay_row(relay, *at, first, last, &c.leader, ix as u64, &c.hub, cx))
                .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                    let (t, at) = (target.clone(), ev.position);
                    let _ = hub.update(cx, |this, cx| this.open_message_menu(t, at, window, cx));
                }).into_any_element()
        }
        Item::Message { id, at, own, system, sender, author, body, attachments, kind, delivery } => {
            let face = sender.as_ref().and_then(|s| c.faces.get(s)).or_else(|| own.then(|| c.faces.get("user")).flatten()).cloned();
            let row = message_row(ix as u64, *at, *own, *system, author, body, attachments, delivery, face, &c.thumbs, c.btn_soft, &c.hub, cx);
            // 右键菜单：复制整条 / 删除本机这一条（本机草稿 kind=message，时间线记录 kind=team_message）。
            let target = crate::chat::MsgTarget { conversation: c.group.clone(), kind, id: id.strip_prefix("local:").unwrap_or(id).to_string(), text: body.clone() };
            let hub = c.hub.clone();
            row.on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                let (t, at) = (target.clone(), ev.position);
                let _ = hub.update(cx, |this, cx| this.open_message_menu(t, at, window, cx));
            }).into_any_element()
        }
    }
}

/// 接力线条目（.relay-item）：左边一条渐变的竖线 + 圆节点，右边「主脑 → 成员 / 成员 提交 状态」和时间。
#[allow(clippy::too_many_arguments)]
fn relay_row(relay: &Relay, at: i64, first: bool, last: bool, leader: &str, seq: u64, hub: &WeakEntity<Hub>, cx: &mut App) -> AnyElement {
    let mut line = div().flex().items_center().flex_wrap().gap(px(8.)).min_h(px(21.)).text_size(px(12.5));
    let node = match relay {
        Relay::Handoff { to, text: _ } => {
            line = line
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(leader.to_string()))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x7f74b4)).child("→"))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(to.clone()));
            Node::Handoff
        }
        Relay::Return { who, task, state, tone } => {
            line = line
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(who.clone()))
                .child(div().text_color(rgb(MUTED)).child("提交"))
                .child(tag(state.clone(), *tone))
                .child(div().text_size(px(12.)).text_color(rgb(FAINT)).child(format!("任务 {task}")));
            Node::Tone(*tone)
        }
        Relay::Note { .. } => {
            line = line.child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("同席"));
            Node::Note
        }
    };
    line = line.child(div().text_size(px(12.)).text_color(rgb(FAINT)).child(data::hm(at)));
    let body: Option<AnyElement> = match relay {
        Relay::Handoff { text, .. } => Some(relay_text(text, false, seq, hub, cx)),
        Relay::Note { text } => Some(relay_text(text, true, seq, hub, cx)),
        Relay::Return { .. } => None,
    };
    let mut node_el = div().w(px(11.)).h(px(11.)).flex_none().mt(px(5.)).rounded_full().border_2();
    node_el = match node {
        Node::Handoff => node_el.bg(rgb(LILAC)).border_color(white()).shadow(vec![ui::ring(rgb(LILAC).into(), 1.5)]),
        Node::Tone(Tone::Done) => node_el.bg(white()).border_color(rgb(OK)),
        Node::Tone(Tone::Stopped) => node_el.bg(white()).border_color(rgb(WARN)),
        Node::Tone(Tone::Failed) => node_el.bg(white()).border_color(rgb(ERR)),
        Node::Note => node_el.bg(white()).border_color(rgb(GRAY)),
    };
    let connector = if first && last { None } else {
        Some(div().absolute().left(px(4.5)).w(px(1.5)).rounded(px(2.))
            .bg(linear_gradient(180., linear_color_stop(rgba(0xa598d880), 0.), linear_color_stop(rgba(0x8db6de80), 1.)))
            .when(first, |d| d.top(px(14.))).when(!first, |d| d.top(px(0.)))
            .when(last, |d| d.h(px(14.))).when(!last, |d| d.bottom(px(0.))))
    };
    div().relative().flex().gap(px(12.)).max_w(px(760.)).ml(px(14.)).pt(px(4.)).pb(px(10.))
        .when(last, |d| d.mb(px(20.)))
        .when_some(connector, |d, c| d.child(c))
        .child(node_el)
        .child(div().flex_1().min_w_0().child(line).when_some(body, |d, b| d.child(b)))
        .into_any_element()
}

enum Node { Handoff, Tone(Tone), Note }

fn tag(state: String, tone: Tone) -> Div {
    let (bg, fg) = match tone {
        Tone::Done => (0x4a9f7b21, OK),
        Tone::Stopped => (0xb5873a21, WARN),
        Tone::Failed => (0xb0634f1c, ERR),
    };
    div().px(px(9.)).rounded_full().text_size(px(12.)).line_height(px(20.)).bg(rgba(bg)).text_color(rgb(fg)).child(state)
}

/// relayout of `.relay-text`：fit-content 的白底小卡片；note 用 Markdown。
fn relay_text(text: &str, markdown: bool, seq: u64, hub: &WeakEntity<Hub>, cx: &mut App) -> AnyElement {
    let inner: AnyElement = if markdown {
        let mut links = md::Links { hub: hub.clone(), cx };
        md::render_styled(&md::parse(text), seq, 13., 22.1, rgb(0x4b5372).into(), md::Style::BUBBLE.with_p(6.), Some(&mut links)).into_any_element()
    } else {
        Paragraph::new(vec![Span { text: text.to_string(), kind: TextKind::Plain }], 13., 22.1, rgb(0x4b5372).into()).into_any_element()
    };
    // 第二轮扁平：去白描边和投影，只留一层淡底（rgb(255 255 255 / .3)）。
    div().mt(px(5.)).flex().child(div().max_w(relative(1.)).px(px(13.)).py(px(8.)).border_1().border_color(rgba(0x00000000)).rounded_tl(px(4.)).rounded_tr(px(12.))
        .rounded_br(px(12.)).rounded_bl(px(12.)).bg(rgba(0xffffff4d))
        .text_size(px(13.)).line_height(px(22.1)).text_color(rgb(0x4b5372)).child(inner))
        .into_any_element()
}

/// 团队消息（.project-team-message）：自己的靠右、成员的和主脑的靠左带 35px 头像，系统消息小一号。
#[allow(clippy::too_many_arguments)]
fn message_row(ix: u64, at: i64, own: bool, system: bool, author: &str, body: &str, attachments: &[Attachment], delivery: &str,
               face: Option<Rc<Face>>, thumbs: &Entity<Thumbs>, btn_soft: Hsla, hub: &WeakEntity<Hub>, cx: &mut App) -> Div {
    let meta = div().flex().items_center().gap(px(10.)).mb(px(8.)).text_size(px(12.)).line_height(px(17.))
        .when(own, |d| d.justify_end())
        .child(div().font_weight(FontWeight::BOLD).text_color(rgb(0x394057)).child(author.to_string()))
        .child(div().text_color(rgb(FAINT)).child(data::hm(at)));
    let seq = ix;
    let body: AnyElement = if own {
        Paragraph::new(vec![Span { text: body.to_string(), kind: TextKind::Plain }], 14., 24.5, rgb(0x3f4762).into()).into_any_element()
    } else if body.is_empty() {
        div().into_any_element()
    } else {
        let mut links = md::Links { hub: hub.clone(), cx };
        let (size, line, color) = if system { (11., 19., 0x7e8a98) } else { (14., 24.5, 0x39404f) };
        md::render_styled(&md::parse(body), seq, size, line, rgb(color).into(), md::Style::BUBBLE.with_p(if system { 8. } else { 10. }), Some(&mut links)).into_any_element()
    };
    let bubble = if own {
        // 你的消息也是扁平的按钮色淡底（theme.css 第二轮扁平，--r-m 12）。
        div().px(px(14.)).py(px(10.)).border_1().border_color(rgba(0x00000000)).rounded(px(12.)).bg(btn_soft).text_color(rgb(0x3f4762))
    } else if system {
        div().px(px(10.)).py(px(7.)).border_1().border_color(rgba(0x00000000)).rounded_tl(px(4.)).rounded_tr(px(16.)).rounded_br(px(16.)).rounded_bl(px(16.))
            .bg(rgba(0xffffff42)).text_color(rgb(0x7e8a98))
    } else {
        div().px(px(14.)).py(px(10.)).border_1().border_color(rgba(0x00000000)).rounded_tl(px(4.)).rounded_tr(px(16.)).rounded_br(px(16.)).rounded_bl(px(16.))
            .bg(rgba(0xffffff4d)).text_color(rgb(0x39404f))
    }.child(body);
    let attach = (!attachments.is_empty()).then(|| crate::chat::attachments_block(attachments, thumbs, seq, cx));
    let delivery_row = (!delivery.is_empty()).then(|| div().flex().items_center().gap(px(4.)).mt(px(7.)).text_size(px(12.)).text_color(rgb(FAINT))
        .when(own, |d| d.justify_end()).child(icon("check", 12., rgb(FAINT))).child(delivery.to_string()));
    let avatar: AnyElement = if own {
        match face { Some(f) => ui::face(&f, 35., 11., 1.5), None => system_avatar("你") }
    } else if let Some(f) = face {
        ui::face(&f, 35., 11., 1.5)
    } else {
        system_avatar("·")
    };
    // 气泡最宽：自己 min(72%, 680px)，成员 / 同席 min(86%, 820px)。
    let (pct, cap) = if own { (0.72, 680.) } else { (0.86, 820.) };
    let col = div().flex_1().min_w_0().max_w(px(cap)).child(meta).child(bubble).when_some(attach, |d, a| d.child(a)).when_some(delivery_row, |d, r| d.child(r));
    div().w_full().mb(px(16.)).flex().when(own, |d| d.justify_end())
        .child(div().flex().gap(px(10.)).max_w(relative(pct)).when(own, |d| d.flex_row_reverse()).child(avatar).child(col))
}

/// .system-avatar：20×20、7 圆角、#dfe3e8 底、#737d89 字。
fn system_avatar(text: &str) -> AnyElement {
    div().size(px(20.)).flex_none().rounded(px(7.)).bg(rgb(0xdfe3e8)).text_color(rgb(0x737d89)).text_size(px(11.))
        .flex().items_center().justify_center().child(text.to_string()).into_any_element()
}

#[cfg(test)]
mod tests {
    // 不能 use super::*：gpui 的 test 宏会盖掉标准 #[test]。
    use super::{items, relay_of, signature, Item, Relay, Tone};
    use crate::types::{Conversation, ConversationDetail, Message, ProjectTeamMessage};

    fn item(kind: &str, sender: Option<&str>, content: &str) -> ProjectTeamMessage {
        ProjectTeamMessage {
            id: format!("t{content}"), project_id: "p".into(), conversation_id: "g".into(), kind: kind.into(),
            sender_agent: sender.map(str::to_string), content: content.into(), created_at: 10, ..Default::default()
        }
    }

    #[test]
    fn relay_classifies_handoff_return_and_note() {
        assert_eq!(relay_of("主脑 → Claude：把团队对话页搬过来"),
            Some(Relay::Handoff { to: "Claude".into(), text: "把团队对话页搬过来".into() }));
        assert_eq!(relay_of("Claude 交回任务 d870c4f6：做完，已提交"),
            Some(Relay::Return { who: "Claude".into(), task: "d870c4f6".into(), state: "做完，已提交".into(), tone: Tone::Done }));
        assert_eq!(relay_of("Claude 交回任务 t1：被停下来了").map(|r| matches!(r, Relay::Return { tone: Tone::Stopped, .. })), Some(true));
        assert_eq!(relay_of("Claude 交回任务 t1：构建失败").map(|r| matches!(r, Relay::Return { tone: Tone::Failed, .. })), Some(true));
        assert_eq!(relay_of("随手记一笔"), None);
        assert_eq!(relay_of("主脑 → 格式不对"), None);
        // 附件块不算正文。
        assert_eq!(relay_of("主脑 → Claude：看图\n\n```tongxi-attachments\n[{\"name\":\"a.png\",\"mime\":\"image/png\",\"bytes\":1,\"path\":\"C:\\\\a.png\"}]\n```"),
            Some(Relay::Handoff { to: "Claude".into(), text: "看图".into() }));
    }

    #[test]
    fn items_filter_room_dedupe_and_order() {
        let detail = ConversationDetail {
            conversation: Conversation { id: "g".into(), ..Default::default() },
            messages: vec![Message { id: "m1".into(), content: "本地".into(), sender_id: "user".into(), created_at: 30, ..Default::default() }],
            project_team_messages: vec![
                item("agent", Some("claude-win"), "第二句"),
                item("system", None, "主脑 → Claude：派活"),
                // 已经作为聊天消息显示过，不重复画。
                ProjectTeamMessage { source_message_id: Some("m1".into()), created_at: 30, ..item("user", None, "本地") },
                ProjectTeamMessage { conversation_id: "other".into(), ..item("system", None, "别的群") },
            ],
            ..Default::default()
        };
        let rows = items(&detail, &|id| id.to_string());
        // 团队记录里那条「本地」是本机消息的副本不重复画，本机消息自己在时间线末尾。
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_relay() && !rows[1].is_relay());
        assert_eq!(rows[0].at(), 10);
        assert_eq!(rows[2].id(), "local:m1");
    }

    #[test]
    fn local_drafts_join_the_timeline_with_delivery_line() {
        let detail = ConversationDetail {
            conversation: Conversation { id: "g".into(), ..Default::default() },
            messages: vec![Message { id: "m1".into(), content: "存一笔".into(), sender_id: "user".into(), status: "local_only".into(), created_at: 30, ..Default::default() }],
            project_team_messages: vec![ProjectTeamMessage { source_message_id: Some("m1".into()), created_at: 30, ..item("user", None, "存一笔") }],
            ..Default::default()
        };
        let rows = items(&detail, &|id| id.to_string());
        assert_eq!(rows.len(), 1);
        match &rows[0] {
            Item::Message { id, own, kind, delivery, body, .. } => {
                assert_eq!((id.as_str(), *own, *kind, body.as_str()), ("local:m1", true, "message", "存一笔"));
                assert_eq!(delivery, "已保存到本机 · 尚未发送");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn items_name_authors_and_keep_system_flag() {
        let detail = ConversationDetail {
            conversation: Conversation { id: "g".into(), ..Default::default() },
            project_team_messages: vec![item("agent", Some("claude-win"), "在"), item("system", Some("hub"), "系统说明")],
            ..Default::default()
        };
        let rows = items(&detail, &|id| if id == "claude-win" { "Claude".into() } else { id.into() });
        match (&rows[0], &rows[1]) {
            (Item::Message { author, own, sender, .. }, Item::Message { system, sender: none, .. }) => {
                assert_eq!(author, "Claude");
                assert!(!own);
                assert_eq!(sender.as_deref(), Some("claude-win"));
                assert!(*system);
                assert_eq!(none.as_deref(), Some("hub"));
            }
            _ => panic!("{rows:?}"),
        }
    }

    #[test]
    fn signature_tracks_team_messages() {
        let mut detail = ConversationDetail { conversation: Conversation { id: "g".into(), ..Default::default() }, ..Default::default() };
        let before = signature(&detail);
        detail.project_team_messages.push(item("system", None, "主脑 → Claude：派活"));
        assert_ne!(before, signature(&detail));
    }
}
