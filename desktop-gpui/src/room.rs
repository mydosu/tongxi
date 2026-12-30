//! 项目成员会话页：project_agent_view.ts 的 projectAgentPage + agentChatChrome，记录照 agent_transcript.ts，
//! 操作照 main.ts 的 bindProjectChatHost / sendProjectAgentChat / steerReply / syncProjectAgentChat。

use std::{collections::{HashMap, HashSet}, rc::Rc, time::{Duration, Instant}};

use gpui_kit::{
    component::{input::Textarea, message_scroller::MessageScroller},
    prelude::FluentBuilder as _, *,
};
use serde_json::json;

use crate::{
    data::{self, busy_in, entry_busy, Entry},
    harness_key, md, motion, prefs,
    snapshot::base_agent,
    text::{Kind, Paragraph, Span},
    transport::invoke,
    types::{ChatQuestion, ConversationDetail, Message, RunRecord, RuntimeSnapshot},
    ui::{self, header_button, icon, page_header, primary_button, text_button, title_block, INK, LINE},
    Hub, Room, Thumbs,
};

/// 原生支持中途插话的成员（Codex turn/steer、Claude 写入运行中会话）；其他成员先停下当前回复再发。
const NATIVE_STEER: [&str; 2] = ["codex-win", "claude-win"];

impl Hub {
    /// main.ts 的 loadProjectAgentChat：取这条成员会话的详情，画记录、恢复草稿。
    pub fn open_room(&mut self, group: String, agent: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.rooms_by_group.get(&group).and_then(|rs| rs.iter().find(|r| r.agent_id == agent)).map(|r| r.conversation_id.clone()) else { return };
        let task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": chat }));
        cx.spawn_in(window, async move |this, cx| {
            let detail = task.await;
            let _ = this.update_in(cx, |this, window, cx| match detail {
                Err(e) => this.toast(e, true, cx),
                Ok(detail) if this.module.as_deref() == Some(&agent) && this.selected.as_deref() == Some(&group) => {
                    let entries = Rc::new(data::timeline(&agent, &detail, this.runtimes.get(base_agent(&agent))));
                    let n = entries.len();
                    let name = this.member_name(&agent);
                    let draft = prefs::get(&format!("hub.draft.{chat}")).unwrap_or_default();
                    this.input.update(cx, |s, cx| { s.set_placeholder(format!("发消息给 {name}…"), window, cx); s.set_value(draft, window, cx); });
                    this.room = Some(Room { group: group.clone(), agent: agent.clone(), chat: chat.clone(), detail, entries, sending: false, clear_armed: false });
                    this.scroller.update(cx, |s, cx| { s.reset(n, cx); s.scroll_to_end(cx); });
                    cx.notify();
                }
                Ok(_) => {}
            });
        }).detach();
    }

    /// 回复结束、发完消息：重新取一遍这条会话（落库后的正文、工具调用）。
    pub fn reload_room(&mut self, cx: &mut Context<Self>) {
        let Some(room) = &self.room else { return };
        let (chat, agent) = (room.chat.clone(), room.agent.clone());
        let task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": chat }));
        cx.spawn(async move |this, cx| {
            let Ok(detail) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                let runtime = this.runtimes.get(base_agent(&agent)).cloned();
                if let Some(room) = this.room.as_mut().filter(|r| r.chat == chat) {
                    room.detail = detail;
                    let entries = Rc::new(data::timeline(&agent, &room.detail, runtime.as_ref()));
                    this.set_entries(entries, cx);
                }
            });
        }).detach();
    }

    /// 换上新的条目；条数变了告诉虚拟列表（贴着底时跟到底，和网页一样）。
    pub fn set_entries(&mut self, entries: Rc<Vec<Entry>>, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_mut() else { return };
        let (old, new) = (room.entries.len(), entries.len());
        room.entries = entries;
        if new > old { self.scroller.update(cx, |s, cx| { s.append(new - old, cx); }); }
        else if new < old { self.scroller.update(cx, |s, cx| s.reset(new, cx)); }
        else { self.scroller.update(cx, |s, cx| s.remeasure_items(new.saturating_sub(1)..new, cx)); }
        cx.notify();
    }

    pub fn save_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(room) = &self.room { prefs::set(&format!("hub.draft.{}", room.chat), &self.input.read(cx).value()); }
    }

    fn connect_agent(&mut self, agent: String, cx: &mut Context<Self>) {
        let base = base_agent(&agent).to_string();
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{}", harness_key(&agent)), json!({}));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(s) => { let name = this.global_name(&base); this.adopt_runtime(&base, s, cx); this.toast(format!("{name} 原生接口已连接"), false, cx); }
                Err(e) => this.toast(e, true, cx),
            });
        }).detach();
    }

    /// main.ts 的 sendProjectAgentChat：没连接先提示；本会话正在回复时是插话；成员在别处忙就提示；否则发出去再重取会话。
    pub fn send_room(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(room) = &self.room else { return };
        if room.sending { return; }
        let (agent, chat) = (room.agent.clone(), room.chat.clone());
        let text = self.input.read(cx).value().trim().to_string();
        let staged = self.staged_for(&chat).to_vec();
        if text.is_empty() && staged.is_empty() { return; }
        if self.is_staging(&chat) { return self.toast("附件还在保存中，稍等片刻再发送", true, cx); }
        if crate::chat::too_long(&text) { return self.toast(format!("消息不能超过 {} 个字符", crate::chat::MAX_CHARS), true, cx); }
        let base = base_agent(&agent).to_string();
        let runtime = self.runtimes.get(&base);
        let name = self.member_name(&agent);
        if self.is_handed_off(&agent, &chat) { return self.toast(format!("这条会话已交给 {name} 的 CLI，收回到同席后才能发送"), true, cx); }
        if runtime.map_or(true, |r| r.connection != "connected") { return self.toast(format!("请先连接{name}"), true, cx); }
        if data::runs_in(runtime, &chat).iter().any(|r| r.record.status == "cancelling") { return; } // 正在取消：等停稳了再发
        let live = data::runs_in(runtime, &chat).iter().any(|r| entry_busy(&r.record.status) && r.record.status != "cancelling");
        if live { return self.steer_room(agent, chat, text, staged, window, cx); }
        if busy_in(runtime, &chat) { return self.toast(format!("{name} 正在私聊回复"), true, cx); }
        let content = crate::attachments::compose_message(&staged, &text);
        let send = invoke::<RunRecord>(cx, format!("send_{}_message", harness_key(&agent)), json!({ "conversationId": chat, "messageId": crate::chat::message_id_for(&chat, &content), "content": content }));
        if let Some(r) = self.room.as_mut() { r.sending = true; }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = send.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(r) = this.room.as_mut() { r.sending = false; }
                match result {
                    Ok(_) => {
                        crate::chat::forget_message_id(&chat, &crate::attachments::compose_message(&staged, &text));
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::remove(&format!("hub.draft.{chat}"));
                        this.clear_sent_attachments(&chat, &staged);
                        this.reload_room(cx);
                    }
                    Err(e) => this.toast(e, true, cx),
                }
                cx.notify();
            });
        }).detach();
    }

    /// main.ts 的 steerReply：Codex、Claude 原生插话；其他成员先停下这次回复，等它真停了再当新消息发。
    fn steer_room(&mut self, agent: String, chat: String, text: String, staged: Vec<crate::attachments::StagedAttachment>, window: &mut Window, cx: &mut Context<Self>) {
        let base = base_agent(&agent).to_string();
        let name = self.member_name(&agent);
        if NATIVE_STEER.contains(&base.as_str()) {
            let content = crate::attachments::compose_message(&staged, &text);
            let task = invoke::<Message>(cx, "steer_agent_message", json!({ "agentId": base, "conversationId": chat, "messageId": crate::chat::message_id_for(&chat, &content), "content": content }));
            cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |this, window, cx| match result {
                    Ok(_) => {
                        this.input.update(cx, |s, cx| s.set_value("", window, cx));
                        prefs::remove(&format!("hub.draft.{chat}"));
                        this.clear_sent_attachments(&chat, &staged);
                        this.toast(format!("已插话，{name} 会在下一步采纳"), false, cx);
                        this.reload_room(cx);
                    }
                    Err(e) => this.toast(e, true, cx),
                });
            }).detach();
            return;
        }
        self.toast(format!("{name} 不支持中途插话，先停下这次回复再发出你的消息"), false, cx);
        let cancel = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": chat }));
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = cancel.await { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); return; }
            for _ in 0..100 {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let busy = this.update(cx, |this, _| busy_in(this.runtimes.get(&base), &chat)).unwrap_or(false);
                if !busy { let _ = this.update_in(cx, |this, window, cx| this.send_room(window, cx)); return; }
            }
            let _ = this.update(cx, |this, cx| this.toast(format!("{name} 还没停下，稍后再发"), true, cx));
        }).detach();
    }

    /// 停止：主脑第一次点先写交接（brain_wrap_up），两分钟还没停或再点一次就直接停。
    pub fn stop_room(&mut self, cx: &mut Context<Self>) {
        let Some(room) = &self.room else { return };
        let (agent, chat) = (room.agent.clone(), room.chat.clone());
        let stop = invoke::<RuntimeSnapshot>(cx, format!("cancel_{}_run", harness_key(&agent)), json!({ "conversationId": chat }));
        let wrap = (agent.ends_with("-brain") && !self.wrapping.contains(&chat)).then(|| invoke::<bool>(cx, "brain_wrap_up", json!({ "conversationId": chat })));
        cx.spawn(async move |this, cx| {
            let wrapping = match wrap { Some(t) => t.await, None => Ok(false) };
            match wrapping {
                Ok(true) => {
                    let _ = this.update(cx, |this, cx| { this.wrapping.insert(chat.clone()); let l = this.leader.clone(); this.toast(format!("{l}先写交接再停，最多等两分钟；要立即停再点一次停止"), false, cx); });
                    cx.background_executor().timer(Duration::from_secs(120)).await;
                    if this.update(cx, |this, _| this.wrapping.remove(&chat)).unwrap_or(false) { let _ = stop.await; }
                }
                Ok(false) => {
                    let _ = this.update(cx, |this, _| this.wrapping.remove(&chat));
                    match stop.await {
                        Ok(s) => { let _ = this.update(cx, |this, cx| this.adopt_runtime(base_agent(&agent), s, cx)); }
                        Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
                    }
                }
                Err(e) => { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }
            }
        }).detach();
    }

    /// 分享到团队：把这条成员回复转进团队对话（share_project_agent_message），按钮变「已分享到团队」。
    fn share(&mut self, message: String, cx: &mut Context<Self>) {
        let Some(room) = &self.room else { return };
        let task = invoke::<serde_json::Value>(cx, "share_project_agent_message", json!({ "groupId": room.group, "agentChatId": room.chat, "messageId": message }));
        self.shared.insert(message.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await { let _ = this.update(cx, |this, cx| { this.shared.remove(&message); this.toast(e, true, cx); }); }
        }).detach();
    }

    /// 清空这条会话的聊天记录：点两下才清。
    fn clear_room(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_mut() else { return };
        room.clear_armed = !room.clear_armed;
        cx.notify();
        if room.clear_armed { return; }
        let (group, agent) = (room.group.clone(), room.agent.clone());
        let task = invoke::<ConversationDetail>(cx, "clear_project_chat", json!({ "conversationId": room.chat }));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(_) => {
                    this.toast("聊天记录已清空，下一条消息从新会话开始", false, cx);
                    this.open_room(group, agent, window, cx);
                }
                Err(e) => { let e = ui::relabel(&e, &this.leader); this.toast(e, true, cx) }
            });
        }).detach();
    }

    pub fn room_page(&mut self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = self.room.as_ref().expect("room");
        let (agent, chat, group) = (room.agent.clone(), room.chat.clone(), room.group.clone());
        let sending = room.sending;
        let name = self.member_name(&agent);
        let project = self.detail.as_ref().and_then(|d| d.project.as_ref()).map(|p| p.name.clone()).unwrap_or_default();
        let runtime = self.runtimes.get(base_agent(&agent));
        let connection = runtime.map(|r| r.connection.clone()).unwrap_or_default();
        let live_status = data::runs_in(runtime, &chat).iter().find(|r| entry_busy(&r.record.status)).map(|r| r.record.status.clone());
        let busy = busy_in(runtime, &chat);
        let handed = self.is_handed_off(&agent, &chat);
        let steering = live_status.as_deref().is_some_and(|s| s != "cancelling");
        // main.ts 的 updateRuntimeControls：已交给 CLI、别处在回复（不是插话）、没连接时，输入框和发送都不可用。
        let blocked = handed || (!steering && busy) || connection != "connected";
        let f = self.agent_face(&agent);
        let connecting = connection == "connecting";
        let header = page_header(narrow, div().flex().items_center().gap(px(13.)).child(ui::face(&f, 35., 11., 1.5)).child(title_block(name.clone(), format!("{project} · 专属会话"))),
            div().flex().items_center().gap(px(8.))
                // 连接状态（窗口宽 ≤980 时隐藏，theme.css @media max-width 980）。
                .when(!narrow, |d| d.child(div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(rgb(0x666d8c))
                    .child(div().size(px(7.)).rounded_full().bg(if connection == "connected" { rgb(0x4a9f7b) } else { rgb(0xb4b9c1) }))
                    .child(match connection.as_str() { "connected" => "已连接", "connecting" => "正在连接", _ => "未连接" })))
                .when(connection != "connected", |d| d.child(header_button("connect-project-agent", if connecting { "正在连接…".to_string() } else { format!("连接 {name}") })
                    .when(connecting, |d| d.opacity(0.55))
                    .on_click({ let agent = agent.clone(); cx.listener(move |this, _, _, cx| if !connecting { this.connect_agent(agent.clone(), cx) }) })))
                .child(header_button("project-team-return", "团队对话").on_click(cx.listener(move |this, _, window, cx| this.select_module(group.clone(), "team".into(), window, cx)))));
        // 子栏：设置说明、在 CLI 中打开 / 收回到同席、本会话在回复时的「停止」。两个 margin-left:auto 平分空白。
        let note: SharedString = if handed { format!("这条会话已交给 {name} 的 CLI，同席暂停使用；关闭 CLI 窗口或点“收回到同席”后继续。").into() }
            else { "本项目会话 · 模型由项目成员配置统一管理".into() };
        let heading = div().h(px(36.)).flex_none().flex().items_center().gap(px(12.)).px(px(2.)).pt(px(4.)).pb(px(8.)).border_b_1().border_color(rgba(LINE))
            .child(div().min_w_0().truncate().text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x7f86a3)).child(note))
            .child(div().flex_1())
            .when(!busy && !handed && self.room.as_ref().is_some_and(|r| !r.detail.messages.is_empty()), |d| {
                let armed = self.room.as_ref().is_some_and(|r| r.clear_armed);
                d.child(text_button("clear-chat", if armed { "确认清空？删了找不回来" } else { "清空聊天记录" })
                    .when(armed, |d| d.text_color(rgb(0xb0634f)))
                    .tooltip(ui::hover_tip("只清这条会话：删掉同席里的聊天记录，下一条消息从新会话开始。派活结果、用量和交接都保留"))
                    .on_click(cx.listener(|this, _, window, cx| this.clear_room(window, cx))))
            })
            .child(text_button("open-cli", if handed { "收回到同席" } else { "在 CLI 中打开" })
                .tooltip(ui::hover_tip(format!("在新终端里用 {name} 自己的 CLI 续上这条原生会话")))
                .on_click({ let (agent, chat) = (agent.clone(), chat.clone()); cx.listener(move |this, _, window, cx| this.toggle_cli(agent.clone(), chat.clone(), window, cx)) }))
            .when(busy, |d| d.child(div().flex_1()).child(div().id("stop").flex().items_center().gap(px(6.)).px(px(10.)).py(px(3.)).rounded(px(8.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0xb4473a))
                .when(live_status.as_deref() != Some("cancelling"), |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xb4473a14)))).when(live_status.as_deref() == Some("cancelling"), |d| d.opacity(0.6))
                .tooltip(ui::hover_tip("停止当前回复（Esc）")).on_click(cx.listener(|this, _, _, cx| this.stop_room(cx)))
                .child(div().size(px(8.)).rounded(px(2.)).bg(rgb(0xb4473a))).child(if live_status.as_deref() == Some("cancelling") { "正在停止…" } else { "停止" })));
        let entries = self.room.as_ref().unwrap().entries.clone();
        let names: HashMap<String, String> = entries.iter().map(|e| (e.author.clone(), self.member_name(&e.author))).collect();
        let mut questions: HashMap<String, Vec<ChatQuestion>> = HashMap::new();
        if let Some(r) = self.room.as_ref() { for q in r.detail.chat_questions.iter() { questions.entry(q.message_id.clone()).or_default().push(q.clone()); } }
        let arrive = crate::chat::arrive_frames(self, &chat, entries.iter().map(|e| e.id.as_str()));
        let (total, empty) = (entries.len(), entries.is_empty());
        let ec = Rc::new(EntryCx { names, shared: self.shared.clone(), hub: cx.weak_entity(), btn: self.btn, btn_soft: self.btn_soft, thumbs: self.thumbs.clone(), chat: chat.clone(), questions, total, disclosures: self.motion.disclosures.clone(), now: self.motion.now() });
        // 滚到底的浮动按钮：Tauri 是 agent_transcript.ts 的「回到最新 ↓」（`<button class="agent-jump-latest">`），
        // 出现条件 = 用户往上翻了（`this.jump.hidden = this.following`，离底 64px 内算跟随），
        // 样式照 agent_transcript.css:59 / theme.css:241：胶囊、padding 6px 12px、圆角 20、1px #e1e6ef、
        // 白 .85 底、#708198、11px、0 3px 12px #d7dde64d（gpui 的 Button 内建下箭头代替文末的 ↓）。
        let list = MessageScroller::new("transcript", self.scroller.clone(), move |ix, _, cx| crate::chat::arrive_wrap(entry(&entries[ix], ix, &ec, cx), arrive.get(&entries[ix].id)))
            .with_jump_button_label("回到最新 ↓")
            .with_jump_button_renderer(|button| {
                button
                    .label("回到最新")
                    .compact()
                    .h(px(28.))
                    .px(px(12.))
                    .py(px(6.))
                    .rounded(px(20.))
                    .border_1()
                    .border_color(rgba(0xe1e6efff))
                    .bg(rgba(0xffffffd9))
                    .text_color(rgb(0x708198))
                    .text_size(px(11.))
            })
            .flex_1().min_h_0();
        let welcome = div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap(px(10.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(format!("与 {name} 一起工作")))
            .child(div().text_size(px(13.)).line_height(px(21.)).text_color(rgb(0x878d96)).flex().flex_col().items_center()
                .child("在这里直接交给它一项任务。").child("项目执行的思考、工具和回复也会显示在这条会话中。"));
        let tray = crate::attachments::composer_tray(self, &chat, &self.thumbs, cx);
        let hub_paste = cx.weak_entity();
        let chat_paste = chat.clone();
        let chat_attach = chat.clone();
        let chat_drop = chat.clone();
        let th = crate::chat::composer_h(self, window, cx, 50.4, 25.2);
        let textarea = Textarea::new(&self.input).appearance(false).disabled(blocked).h(px(th)).on_paste(move |clipboard, _window, cx| {
            let Some(hub) = hub_paste.upgrade() else { return false };
            let mut handled = false;
            let _ = hub.update(cx, |this, cx| {
                handled = this.paste_clipboard_for_room(chat_paste.clone(), clipboard, cx);
            });
            handled
        });
        let handle = crate::chat::composer_handle(self, th, cx);
        let can_send = !sending && !blocked && !self.is_staging(&chat);
        let composer = div().id("room-composer").relative().flex_none().border_t_1().border_color(rgba(LINE)).px(px(24.)).pt(px(12.)).pb(px(14.)).flex().flex_col().gap(px(8.)).mx(px(-20.)).mt(px(6.))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| this.stage_external_paths_for_room(chat_drop.clone(), paths.paths().to_vec(), cx)))
            .child(handle)
            .when_some(tray, |d, t| d.child(t))
            .child(div().h(px(th)).text_size(px(14.)).line_height(px(25.2)).text_color(rgb(0x424f61)).child(textarea))
            .child(div().h(px(37.)).flex().items_center().gap(px(12.))
                .child(crate::attachments::attach_button("attach").mr(px(2.))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_attachments_for_room(chat_attach.clone(), cx))))
                .child(div().flex_1())
                .child(primary_button("send", self.btn, if sending { "发送中…" } else if steering { "插话引导" } else { "发送" }, !can_send)
                    .on_click(cx.listener(|this, _, window, cx| this.send_room(window, cx)))
                    .child(icon("arrow", 15., white()))));
        crate::chat::composer_drag_root(div().relative().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK)), cx)
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().px(px(20.)).pt(px(12.)).pb(px(14.)).child(heading)
                .child(if empty { welcome.into_any_element() } else { crate::chat::scroll_area(list.into_any_element(), cx).into_any_element() }).child(composer))
            .children(crate::chat::overlays(self, window, cx))
    }
}

/// 一页成员会话要用的、整页共用的东西。
struct EntryCx {
    names: HashMap<String, String>,
    shared: HashSet<String>,
    hub: WeakEntity<Hub>,
    btn: Hsla,
    btn_soft: Hsla,
    thumbs: Entity<Thumbs>,
    chat: String,
    questions: HashMap<String, Vec<ChatQuestion>>,
    total: usize,
    disclosures: motion::DisclosureTracker,
    now: Instant,
}

/// 成员交回卡片头（handoff.ts 的 handoffHtml + theme.css .handoff-*）：三色状态胶囊、等宽任务号、分支名（悬停显示工作树）。
fn handoff_head(h: &data::Handoff, key: u64) -> Div {
    let (fg, bg) = match h.tone { data::HandoffTone::Ok => (0x4a9f7b, 0x4a9f7b1f), data::HandoffTone::Warn => (0xb5873a, 0xb5873a1f), data::HandoffTone::Err => (0xb0634f, 0xb0634f1f) };
    div().flex().flex_wrap().items_center().gap_x(px(10.)).gap_y(px(6.)).mb(px(10.)).text_size(px(12.)).text_color(rgb(0x7f86a3))
        .child(div().px(px(9.)).rounded_full().font_weight(FontWeight::SEMIBOLD).text_color(rgb(fg)).bg(rgba(bg)).child(h.state.clone()))
        .child(Paragraph::inline(vec![Span { text: format!("任务 {}", h.task), kind: Kind::Mono }], 11.5, 17., rgb(0x7f86a3).into()))
        .when_some(h.branch.clone(), |d, b| {
            let label = match &h.branch_note { Some(n) => format!("{b} · {n}"), None => b };
            d.child(div().id(("handoff-branch", key)).min_w_0().overflow_hidden().tooltip(ui::hover_tip(h.worktree.clone().unwrap_or_default()))
                .child(Paragraph::inline(vec![Span { text: label, kind: Kind::Mono }], 11.5, 17., rgb(0x7f86a3).into())))
        })
}

/// 一条记录（agent_transcript.ts 的 agent-transcript-entry）：成员回复铺满整行、不套气泡；你的消息靠右、按钮色淡底；
/// 同席或主脑发给成员的（派活、交回）是一层淡白底。条目间距 28，列表内边距 20 6 24。
fn entry(e: &Entry, ix: usize, c: &EntryCx, cx: &mut App) -> AnyElement {
    let own = !e.agent && e.author == "user";
    let busy = entry_busy(&e.status);
    let hub = &c.hub;
    let live = if busy { if e.status == "cancelling" { "正在停止…" } else { "正在处理…" } } else if e.status == "interrupted" { "已中断" } else { "" };
    let label = c.names.get(&e.author).cloned().unwrap_or_else(|| e.author.clone());
    let meta = div().flex().items_center().gap(px(12.)).mb(px(10.)).text_size(px(12.)).line_height(px(17.))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(label))
        .child(div().text_color(rgb(0x7f86a3)).child(data::hm(e.at)))
        .when(!live.is_empty(), |d| d.child(div().ml_auto().text_color(rgb(0x718aa6)).child(live)));
    let seq = e.id.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));
    let attachments = (!e.attachments.is_empty()).then(|| crate::chat::attachments_block(&e.attachments, &c.thumbs, seq, cx));

    // 穿插：一段想、一次调用、一段说；没有标记时「思考块 + 汇总工具 + 正文」。
    let flow = data::flow_of(e);
    let mut parts: Vec<AnyElement> = Vec::new();
    let md_of = |text: &str, key: u64, cx: &mut App| -> AnyElement {
        let mut links = md::Links { hub: hub.clone(), cx };
        let (size, line) = if e.agent { (15., 28.5) } else { (14., 25.9) };
        md::render_styled(&md::parse(text), key, size, line, rgb(0x363d55).into(), md::Style::MEMBER, Some(&mut links)).into_any_element()
    };
    match &flow {
        Some(flow) => {
            let last = flow.len().saturating_sub(1);
            for (k, part) in flow.iter().enumerate() {
                match part.kind {
                    data::FlowKind::Thought => parts.push(crate::chat::thought_view(format!("{}:{k}", e.id), &part.text, busy && k == last, ix, true, hub, &c.disclosures, c.now, cx)),
                    data::FlowKind::Tool => if let Some(ev) = e.tools.iter().find(|t| t.event_id == part.text) { parts.push(crate::chat::tool_line(&e.id, ev, ix, true, hub, &c.disclosures, c.now, cx)); },
                    data::FlowKind::Text => parts.push(div().mb(px(10.)).child(md_of(&part.text, seq.wrapping_add(k as u64 + 1), cx)).into_any_element()),
                    // agent_transcript.ts 的 agent-turn-steer：插话画在回复里被打断的位置，白 .3 淡底、上下各 12。
                    data::FlowKind::Steer => if let Some(s) = e.steers.get(&part.text) {
                        let who = if s.author == "user" { "插话".to_string() } else { c.names.get(&s.author).cloned().unwrap_or_else(|| s.author.clone()) };
                        parts.push(div().my(px(12.)).px(px(16.)).py(px(11.)).rounded(px(12.)).bg(rgba(0xffffff4d))
                            .child(div().flex().items_center().gap(px(12.)).mb(px(10.)).text_size(px(12.)).line_height(px(17.))
                                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(who))
                                .child(div().text_color(rgb(0x7f86a3)).child(data::hm(s.at))))
                            .child(Paragraph::new(vec![Span { text: s.body.clone(), kind: Kind::Plain }], 14., 25.9, rgb(0x515d6d).into()))
                            .into_any_element());
                    },
                }
            }
        }
        None => {
            let plain = data::plain_thought(&e.thought);
            if !plain.is_empty() && e.agent { parts.push(crate::chat::thought_view(format!("{}:plain", e.id), &plain, busy, ix, true, hub, &c.disclosures, c.now, cx)); }
            if e.agent { if let Some(t) = crate::chat::tool_summary(&e.id, &crate::chat::loose_tools(e, None), ix, true, hub, &c.disclosures, c.now, cx) { parts.push(t); } }
            let waiting = if busy && e.thought.is_empty() && e.tools.is_empty() { "正在等待原生输出…" } else { "" };
            let text = if e.body.is_empty() { waiting.to_string() } else { e.body.clone() };
            if !text.is_empty() {
                // 只有你亲手打的话按原文显示；派活、交回、同席通知都是 Markdown，交回再加一行卡片头。
                let handoff = (!e.agent && !own).then(|| data::parse_handoff(&text)).flatten();
                parts.push(if own {
                    Paragraph::new(vec![Span { text, kind: Kind::Plain }], 14., 25.9, rgb(0x3f4762).into()).into_any_element()
                } else if let Some(h) = handoff {
                    div().child(handoff_head(&h, seq)).child(md_of(&h.body, seq, cx)).into_any_element()
                } else { md_of(&text, seq, cx) });
            }
        }
    }
    let is_handoff = !e.agent && !own && data::parse_handoff(&e.body).is_some();
    let share = (e.agent && e.status == "completed").then(|| e.message_id.clone()).flatten();
    let error = e.error.clone().or_else(|| (e.status == "failed").then(|| "本次运行失败，已有内容已保留。".to_string()));
    let qs = c.questions.get(e.message_id.as_deref().unwrap_or(""));
    let card = div().flex().flex_col().min_w_0().child(meta)
        .children(parts)
        .children(attachments)
        .when_some(error, |d, err| d.child(div().mt(px(8.)).child(Paragraph::new(vec![Span { text: err, kind: Kind::Plain }], 12., 19., rgb(0xb0634f).into()))))
        .children(qs.into_iter().flatten().enumerate().map(|(i, q)| crate::chat::question_card(q, &format!("r{ix}-{i}"), c.btn, hub)))
        .when_some(share, |d, id| {
            let done = c.shared.contains(&id);
            let hub = hub.clone();
            d.child(div().id(SharedString::from(format!("share-{id}"))).mt(px(10.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x7f86a3)).when(!done, |d| d.cursor_pointer().hover(|d| d.text_color(rgb(0x4b5373))))
                .on_click(move |_, _, cx| if !done { let id = id.clone(); let _ = hub.update(cx, |this, cx| this.share(id, cx)); })
                .child(if done { "已分享到团队" } else { "分享到团队" }))
        });
    let card = if own { card.max_w(relative(0.78)).px(px(16.)).py(px(10.)).rounded(px(12.)).bg(c.btn_soft) }
        else if e.agent { card.w_full().px(px(2.)) }
        else if is_handoff { card.w_full().px(px(18.)).pt(px(12.)).pb(px(14.)).rounded(px(12.)).bg(rgba(0xffffff4d)) }
        else { card.w_full().px(px(16.)).py(px(11.)).rounded(px(12.)).bg(rgba(0xffffff4d)) };
    // 右键菜单：复制整条 / 删除本机这一条。
    let target = e.message_id.clone().map(|id| crate::chat::MsgTarget { conversation: c.chat.clone(), kind: "message", id, text: e.body.clone() });
    let hub_menu = hub.clone();
    div().w_full().px(px(6.)).pt(px(if ix == 0 { 20. } else { 0. })).pb(px(if ix + 1 == c.total { 24. } else { 28. })).flex().flex_col()
        .when(own, |d| d.items_end()).child(card)
        .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
            if let Some(t) = target.clone() { let at = ev.position; let _ = hub_menu.update(cx, |this, cx| this.open_message_menu(t, at, window, cx)); }
        })
        .into_any_element()
}
