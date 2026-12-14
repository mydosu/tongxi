//! 项目成员会话页：project_agent_view.ts 的 projectAgentPage + agentChatChrome，记录照 agent_transcript.ts，
//! 操作照 main.ts 的 bindProjectChatHost / sendProjectAgentChat / steerReply / syncProjectAgentChat。

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    component::{input::Textarea, message_scroller::MessageScroller},
    prelude::FluentBuilder as _, *,
};
use serde_json::json;

use crate::{
    data::{self, busy_in, entry_busy, Entry},
    harness_key, md, prefs,
    snapshot::base_agent,
    text::{Kind, Paragraph, Span},
    thumb,
    transport::invoke,
    types::{ConversationDetail, Message, RunRecord, RuntimeSnapshot},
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
                    this.room = Some(Room { group: group.clone(), agent: agent.clone(), chat: chat.clone(), detail, entries, sending: false });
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
        let base = base_agent(&agent).to_string();
        let runtime = self.runtimes.get(&base);
        let name = self.member_name(&agent);
        if runtime.map_or(true, |r| r.connection != "connected") { return self.toast(format!("请先连接{name}"), true, cx); }
        let live = data::runs_in(runtime, &chat).iter().any(|r| entry_busy(&r.record.status) && r.record.status != "cancelling");
        if live { return self.steer_room(agent, chat, text, staged, window, cx); }
        if busy_in(runtime, &chat) { return self.toast(format!("{name} 正在私聊回复"), true, cx); }
        let content = crate::attachments::compose_message(&staged, &text);
        let send = invoke::<RunRecord>(cx, format!("send_{}_message", harness_key(&agent)), json!({ "conversationId": chat, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }));
        if let Some(r) = self.room.as_mut() { r.sending = true; }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = send.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(r) = this.room.as_mut() { r.sending = false; }
                match result {
                    Ok(_) => {
                        if this.input.read(cx).value().trim() == text { this.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                        prefs::set(&format!("hub.draft.{chat}"), "");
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
            let task = invoke::<Message>(cx, "steer_agent_message", json!({ "agentId": base, "conversationId": chat, "messageId": uuid::Uuid::new_v4().to_string(), "content": content }));
            cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |this, window, cx| match result {
                    Ok(_) => {
                        this.input.update(cx, |s, cx| s.set_value("", window, cx));
                        prefs::set(&format!("hub.draft.{chat}"), "");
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

    pub fn room_page(&mut self, narrow: bool, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = self.room.as_ref().expect("room");
        let (agent, chat, group) = (room.agent.clone(), room.chat.clone(), room.group.clone());
        let sending = room.sending;
        let name = self.member_name(&agent);
        let project = self.detail.as_ref().and_then(|d| d.project.as_ref()).map(|p| p.name.clone()).unwrap_or_default();
        let runtime = self.runtimes.get(base_agent(&agent));
        let connection = runtime.map(|r| r.connection.clone()).unwrap_or_default();
        let busy = busy_in(runtime, &chat);
        let f = self.agent_face(&agent);
        let header = page_header(narrow, div().flex().items_center().gap(px(13.)).child(ui::face(&f, 35., 11., 1.5)).child(title_block(name.clone(), format!("{project} · 专属会话"))),
            div().flex().items_center().gap(px(8.))
                // 连接状态（窗口宽 ≤980 时隐藏，theme.css @media max-width 980）。
                .when(!narrow, |d| d.child(div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(rgb(0x666d8c))
                    .child(div().size(px(7.)).rounded_full().bg(if connection == "connected" { rgb(0x4a9f7b) } else { rgb(0xb4b9c1) }))
                    .child(match connection.as_str() { "connected" => "已连接", "connecting" => "正在连接", _ => "未连接" })))
                .when(connection != "connected", |d| d.child(header_button("connect-project-agent", if connection == "connecting" { "正在连接…".to_string() } else { format!("连接 {name}") })
                    .on_click({ let agent = agent.clone(); cx.listener(move |this, _, _, cx| this.connect_agent(agent.clone(), cx)) })))
                .child(header_button("project-team-return", "团队对话").on_click(cx.listener(move |this, _, window, cx| this.select_module(group.clone(), "team".into(), window, cx)))));
        // 子栏：设置说明、在 CLI 中打开（桌面专属，先是桩）、本会话在回复时的「停止」。两个 margin-left:auto 平分空白。
        let heading = div().h(px(36.)).flex_none().flex().items_center().gap(px(12.)).px(px(2.)).pt(px(4.)).pb(px(8.)).border_b_1().border_color(rgba(LINE))
            .child(div().text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x7f86a3)).child("本项目会话 · 模型由项目成员配置统一管理"))
            .child(div().flex_1())
            .child(text_button("open-cli", "在 CLI 中打开").on_click({ let (agent, chat) = (agent.clone(), chat.clone()); cx.listener(move |_, _, _, cx| {
                let task = invoke::<serde_json::Value>(cx, "open_in_cli", json!({ "agentId": base_agent(&agent), "conversationId": chat }));
                cx.spawn(async move |this, cx| if let Err(e) = task.await { let _ = this.update(cx, |this, cx| this.toast(e, true, cx)); }).detach();
            }) }))
            .when(busy, |d| d.child(div().flex_1()).child(div().id("stop").flex().items_center().gap(px(6.)).px(px(10.)).py(px(3.)).rounded(px(8.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0xb4473a)).cursor_pointer()
                .hover(|d| d.bg(rgba(0xffffff8c))).on_click(cx.listener(|this, _, _, cx| this.stop_room(cx)))
                .child(div().size(px(8.)).rounded(px(2.)).bg(rgb(0xb4473a))).child("停止")));
        let entries = self.room.as_ref().unwrap().entries.clone();
        let names: Rc<std::collections::HashMap<String, String>> = Rc::new(entries.iter().map(|e| (e.author.clone(), self.member_name(&e.author))).collect());
        let (btn_soft, total, thumbs, shared) = (self.btn_soft, entries.len(), self.thumbs.clone(), Rc::new(self.shared.clone()));
        let hub = cx.weak_entity();
        let list = MessageScroller::new("transcript", self.scroller.clone(), move |ix, _, cx| entry(&entries[ix], &names, ix == 0, ix + 1 == total, btn_soft, &thumbs, &shared, &hub, cx))
            .with_jump_button_label("回到最新 ↓").flex_1().min_h_0();
        let tray = crate::attachments::composer_tray(self, &chat, &self.thumbs, cx);
        let hub_paste = cx.weak_entity();
        let chat_paste = chat.clone();
        let chat_attach = chat.clone();
        let textarea = Textarea::new(&self.input).appearance(false).h(px(50.4)).on_paste(move |clipboard, _window, cx| {
            let Some(hub) = hub_paste.upgrade() else { return false };
            let mut handled = false;
            let _ = hub.update(cx, |this, cx| {
                handled = this.paste_clipboard_for_room(chat_paste.clone(), clipboard, cx);
            });
            handled
        });
        let composer = div().flex_none().border_t_1().border_color(rgba(LINE)).px(px(24.)).pt(px(12.)).pb(px(14.)).flex().flex_col().gap(px(8.)).mx(px(-20.)).mt(px(6.))
            .when_some(tray, |d, t| d.child(t))
            .child(div().h(px(50.4)).text_size(px(14.)).line_height(px(25.2)).text_color(rgb(0x424f61)).child(textarea))
            .child(div().h(px(37.)).flex().items_center().gap(px(12.))
                .child(crate::attachments::attach_button("attach").mr(px(2.))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_attachments_for_room(chat_attach.clone(), cx))))
                .child(div().flex_1())
                .child(primary_button("send", self.btn, if sending { "发送中…" } else { "发送" }, sending)
                    .on_click(cx.listener(|this, _, window, cx| this.send_room(window, cx)))
                    .when(!sending, |d| d.child(icon("arrow", 15., white())))));
        div().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK))
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().px(px(20.)).pt(px(12.)).pb(px(14.)).child(heading).child(list).child(composer))
    }
}

/// 一条记录（agent_transcript.ts 的 agent-transcript-entry）：成员回复铺满整行、不套气泡；你的消息靠右、按钮色淡底；
/// 同席或主脑发给成员的（派活、交回）是一层淡白底。条目间距 28，列表内边距 20 6 24。
#[allow(clippy::too_many_arguments)]
fn entry(e: &Entry, names: &std::collections::HashMap<String, String>, first: bool, last: bool, btn_soft: Hsla, thumbs: &Entity<Thumbs>,
         shared: &std::collections::HashSet<String>, hub: &WeakEntity<Hub>, cx: &mut App) -> impl IntoElement {
    let own = !e.agent && e.author == "user";
    let busy = entry_busy(&e.status);
    let live = if busy { if e.status == "cancelling" { "正在停止…" } else { "正在处理…" } } else if e.status == "interrupted" { "已中断" } else { "" };
    let label = names.get(&e.author).cloned().unwrap_or_else(|| e.author.clone());
    let meta = div().flex().items_center().gap(px(12.)).mb(px(10.)).text_size(px(12.)).line_height(px(17.))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(label))
        .child(div().text_color(rgb(0x7f86a3)).child(data::hm(e.at)))
        .when(!live.is_empty(), |d| d.child(div().ml_auto().text_color(rgb(0x718aa6)).child(live)));
    let attachments = (!e.attachments.is_empty()).then(|| div().my(px(8.)).flex().flex_wrap().gap(px(8.)).children(e.attachments.iter().map(|a| {
        div().max_w(px(260.)).flex().items_center().gap(px(8.)).px(px(9.)).py(px(6.)).rounded(px(9.)).border_1().border_color(rgb(0xe2e7ee)).bg(rgb(0xf7f9fc)).text_color(rgb(0x617189))
            .child(match (a.image, a.image.then(|| thumb(thumbs, &a.path, cx)).flatten()) {
                (true, Some(t)) => img(t).size(px(34.)).rounded(px(4.)).object_fit(ObjectFit::Contain).into_any_element(),
                (true, None) => div().size(px(34.)).into_any_element(),
                _ => div().child("▤").into_any_element(),
            })
            .child(div().min_w_0().truncate().text_size(px(14.)).child(a.name.clone()))
            .child(div().text_size(px(10.)).text_color(rgb(0x95a1b2)).child(format!("{} KB", a.kb)))
    })));
    let seq = e.id.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));
    let waiting = if busy && e.thought.is_empty() && e.tools.is_empty() { "正在等待原生输出…" } else { "" };
    let text = if e.body.is_empty() { waiting.to_string() } else { e.body.clone() };
    let has_text = !text.is_empty();
    let body = if own {
        // 你亲手打的话按原文显示（pre-wrap），不当 Markdown。
        Paragraph::new(vec![Span { text, kind: Kind::Plain }], 14., 25.9, rgb(0x3f4762).into()).into_any_element()
    } else if e.agent {
        md::render(&md::parse(&text), seq, 15., 28.5, rgb(0x363d55).into()).into_any_element()
    } else {
        md::render(&md::parse(&text), seq, 14., 25.9, rgb(0x363d55).into()).into_any_element()
    };
    let share = (e.agent && e.status == "completed").then(|| e.message_id.clone()).flatten();
    let card = div().flex().flex_col().min_w_0().child(meta)
        // shortcut: 思考只画收起的「已思考」，点开看全文、和正文穿插显示（thoughtFlow）还没搬。
        .when(!e.thought.trim().is_empty(), |d| d.child(div().mb(px(14.)).flex().child(div().flex().gap(px(6.)).px(px(8.)).py(px(2.)).rounded_full().bg(rgba(0xffffff61)).text_size(px(12.)).text_color(rgb(0x8993a2)).child("›").child(if busy { "思考中" } else { "已思考" }))))
        // shortcut: 工具调用只画一行「N 次工具调用」，逐条展开（tool_activity.ts）还没搬。
        .when(!e.tools.is_empty(), |d| d.child(div().mb(px(10.)).text_size(px(12.)).text_color(rgb(0x8993a2)).child(format!("{} 次工具调用", e.tools.len()))))
        .when(has_text, |d| d.child(body))
        .children(attachments)
        .when_some(e.error.clone(), |d, err| d.child(div().mt(px(8.)).text_size(px(12.)).text_color(rgb(0xb0634f)).child(err)))
        .when_some(share, |d, id| {
            let done = shared.contains(&id);
            let hub = hub.clone();
            d.child(div().id(SharedString::from(format!("share-{id}"))).mt(px(10.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x7f86a3)).when(!done, |d| d.cursor_pointer().hover(|d| d.text_color(rgb(0x4b5373))))
                .on_click(move |_, _, cx| if !done { let id = id.clone(); let _ = hub.update(cx, |this, cx| this.share(id, cx)); })
                .child(if done { "已分享到团队" } else { "分享到团队" }))
        });
    let card = if own { card.max_w(relative(0.78)).px(px(16.)).py(px(10.)).rounded(px(12.)).bg(btn_soft) }
        else if e.agent { card.w_full().px(px(2.)) }
        else { card.w_full().px(px(16.)).py(px(11.)).rounded(px(12.)).bg(rgba(0xffffff4d)) };
    div().w_full().px(px(6.)).pt(px(if first { 20. } else { 0. })).pb(px(if last { 24. } else { 28. })).flex().flex_col()
        .when(own, |d| d.items_end()).child(card)
}
