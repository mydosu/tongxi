//! 侧栏（main.ts 的 app 骨架 + renderList）。数值取自 Chromium 里跑真实 CSS 的计算样式（tools/gen_ref.py）。

use gpui_kit::{
    component::input::{Input, InputEvent, InputState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;

use crate::{
    data,
    text::Paragraph,
    transport::invoke,
    types::Conversation,
    ui::{self, icon, ACCENT2, INK, LINE},
    Filter, Hub, Screen,
};

/// 侧栏宽：theme.css 默认 252，窗口 ≤1120 时 236。
pub fn width(window_w: f32) -> f32 { if window_w <= 1120.0 { 236.0 } else { 252.0 } }

impl Hub {
    pub fn sidebar(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_lowercase();
        let filter = self.filter;
        // shortcut: 搜索框只按会话标题在本地筛；网页是带 search 参数重新调 list_conversations（也搜消息内容）。
        let visible: Vec<usize> = (0..self.conversations.len()).filter(|&i| {
            let c = &self.conversations[i];
            (filter == Filter::All || (filter == Filter::Direct) == (c.kind == "direct"))
                && (query.is_empty() || c.title.to_lowercase().contains(&query) || c.preview.to_lowercase().contains(&query))
        }).collect();
        let has_visible = !visible.is_empty();
        let items: Vec<AnyElement> = visible.into_iter().map(|i| self.conversation_row(i, cx)).collect();
        if !self.first_scroll_done() { self.scroll_sidebar_once(window); }
        let connected = self.agents.iter().filter(|a| self.runtimes.get(&a.id).is_some_and(|r| r.connection == "connected")).count();
        let muted = rgb(0x8d949e);
        let has_update = self.services.app_update.is_some();
        div().w(px(width)).h_full().flex_none().flex().flex_col().pt(px(16.)).px(px(12.)).border_r_1().border_color(rgba(LINE))
            // 顶部：只有左侧 logo + 同席标题与中间空白区挂 Drag；版本号、新建钮放在独立非 Drag 区，避免 Windows 吞点击。
            .child(div().id("brand").flex().items_center().gap(px(10.)).pt(px(2.)).px(px(6.)).pb(px(16.))
                .child(div().id("brand-drag").flex().items_center().gap(px(10.)).window_control_area(WindowControlArea::Drag)
                    .child(img(self.brand.clone()).size(px(34.)).flex_none())
                    .child(div().flex().flex_col()
                        // 「同席」：19px 粗体、字间距 3px，120° 渐变字（#4f587f → #8a7cc0）。渐变 GPUI 文字填不了，逐字取渐变上的色。
                        .child(Paragraph::letters("同席", 19., 23.75, 3., FontWeight::BOLD, vec![rgb(0x5a6290).into(), rgb(0x7f74b4).into()]))
                        .child(div().mt(px(6.)).child(Paragraph::letters("AGENT HUB", 8.5, 12., 2.7, FontWeight::NORMAL, vec![rgb(0x898e94).into()])))))
                .child(div().id("app-version").px(px(5.)).py(px(3.)).rounded(px(5.)).text_size(px(11.))
                    .text_color(if has_update { self.btn } else { rgb(0x8f949b).into() })
                    .when(has_update, |d| d.bg(self.btn.opacity(0.14)))
                    .cursor_pointer().hover(|d| d.bg(rgba(0xffffff8c)))
                    .on_click(cx.listener(|this, _, _, cx| this.check_app_update_cmd(cx)))
                    .child(if self.info.version.is_empty() { "…".into() } else { self.info.version.clone() }))
                .child(div().id("brand-drag-spacer").flex_1().h(px(34.)).window_control_area(WindowControlArea::Drag))
                .child(div().id("new-conversation").size(px(32.)).flex_none().rounded(px(9.)).flex().items_center().justify_center().cursor_pointer().hover(|d| d.bg(rgba(0xffffff99)))
                    .on_click(cx.listener(|this, _, window, cx| this.open_new_conversation(window, cx)))
                    .child(icon("plus", 19., rgb(0x7f74b4)))))
            .child(div().h(px(37.)).flex().items_center().gap(px(7.)).px(px(10.)).rounded(px(12.)).bg(rgba(0xffffff59))
                .child(icon("search", 15., rgb(0x828891)))
                .child(div().flex_1().min_w_0().text_size(px(12.)).child(Input::new(&self.search).appearance(false).text_size(px(12.))))
                .child(div().text_size(px(8.)).font_family("Consolas").text_color(rgb(0x9298a0)).child("Ctrl K")))
            .child(div().mt(px(8.)).p(px(3.)).gap(px(3.)).rounded(px(11.)).flex()
                .children([(Filter::All, "全部"), (Filter::Direct, "私聊"), (Filter::Group, "群聊")].into_iter().map(|(f, label)| {
                    let on = self.filter == f;
                    div().id(label).flex_1().h(px(25.)).rounded(px(8.)).flex().items_center().justify_center().text_size(px(12.)).cursor_pointer()
                        .text_color(if on { rgb(0x4b5373) } else { rgb(0x797f88) }).when(on, |d| d.bg(self.btn.opacity(0.14)))
                        .on_click(cx.listener(move |this, _, _, cx| { this.filter = f; cx.notify(); })).child(label)
                })))
            .child(div().mt(px(18.)).mx(px(6.)).mb(px(8.)).flex().items_center().h(px(17.))
                .child(Paragraph::letters(if self.archived_filter { "归档会话" } else { "最近会话" }, 12., 17., 0.6, FontWeight::NORMAL, vec![muted.into()]))
                .child(div().id("archive-filter").ml_auto().flex().items_center().gap(px(4.)).px(px(6.)).py(px(2.)).rounded(px(6.)).text_size(px(10.))
                    .text_color(if self.archived_filter { rgb(0x4b5373) } else { muted })
                    .when(self.archived_filter, |d| d.bg(self.btn.opacity(0.14)))
                    .hover(|d| d.bg(rgba(0xffffff8c)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.archived_filter = !this.archived_filter;
                        this.refresh_list(false, window, cx);
                        cx.notify();
                    }))
                    .child(icon("archive", 13., if self.archived_filter { Hsla::from(rgb(0x4b5373)) } else { Hsla::from(muted) })).child("归档")))
            .child(div().id("conversations").track_scroll(&self.sidebar_scroll).flex_1().min_h_0().overflow_y_scroll().mx(px(-7.)).px(px(7.)).pt(px(4.)).pb(px(16.))
                .when(self.booted && !has_visible, |d| d.child(div().px(px(12.)).py(px(20.)).text_size(px(12.)).text_color(muted)
                    .child(if self.conversations.is_empty() { "这里还没有会话" } else { "没有匹配的会话" })))
                .children(items))
            // 底部：成员与服务（数字是已连接的成员数）、主题背景。
            .child(div().mx(px(-12.)).px(px(12.)).pt(px(10.)).pb(px(12.)).border_t_1().border_color(rgba(LINE)).flex().gap(px(6.))
                .child(div().id("service-link").flex_1().h(px(37.)).flex().items_center().gap(px(10.)).px(px(10.)).rounded(px(12.)).text_size(px(12.)).cursor_pointer()
                    .when(self.screen == Screen::Services, |d| d.bg(rgba(0xffffff8c))).hover(|d| d.bg(rgba(0xffffff8c)))
                    .on_click(cx.listener(|this, _, _, cx| { this.screen = Screen::Services; cx.notify(); }))
                    .child(icon("settings", 19., rgba(INK))).child("成员与服务")
                    .child(div().ml_auto().px(px(6.)).py(px(2.)).rounded(px(5.)).bg(rgba(0xffffff99)).text_size(px(10.)).line_height(px(15.)).text_color(rgb(0x7f8996)).child(connected.to_string())))
                .child(div().id("theme-link").size(px(38.)).rounded(px(12.)).flex().items_center().justify_center().cursor_pointer().hover(|d| d.bg(rgba(0xffffff8c)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_theme_modal(cx)))
                    .child(icon("palette", 19., rgb(0x6c6aa8)))))
    }

    fn first_scroll_done(&self) -> bool { self.sidebar_scrolled }
    /// 打开时把选中的项目群滚进视野，下面再露两条（网页会记住侧栏滚到哪；新桌面版第一次打开时这样摆）。
    fn scroll_sidebar_once(&mut self, window: &mut Window) {
        let Some(selected) = &self.selected else { return };
        let Some(ix) = self.conversations.iter().position(|c| &c.id == selected) else { return };
        if self.detail.is_none() { return; }
        self.sidebar_scrolled = true;
        let handle = self.sidebar_scroll.clone();
        let target = (ix + 2).min(self.conversations.len() - 1);
        window.on_next_frame(move |_, _| handle.scroll_to_item(target));
    }

    /// 启动侧栏会话就地改名（main.ts startInlineRename）。
    pub fn start_inline_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conv) = self.conversations.iter().find(|c| c.id == id).cloned() else { return };
        let original = conv.title.clone();
        let inp = cx.new(|cx| InputState::new(window, cx).placeholder("会话名称").default_value(original.clone()));
        let cid = id.clone();
        let sub = cx.subscribe_in(&inp, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.commit_inline_rename(cid.clone(), window, cx),
            InputEvent::Blur => this.commit_inline_rename(cid.clone(), window, cx),
            _ => {}
        });
        self.renaming_conv = Some((id, inp, original, sub));
        cx.notify();
    }

    fn commit_inline_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((cur_id, inp, original, _sub)) = self.renaming_conv.take() else { return };
        if cur_id != id {
            return;
        }
        let next = inp.read(cx).value().trim().to_string();
        if next.is_empty() || next == original {
            cx.notify();
            return;
        }
        let task = invoke::<Conversation>(cx, "rename_conversation", json!({ "id": id, "title": next }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(updated) => {
                    if let Some(c) = this.conversations.iter_mut().find(|c| c.id == updated.id) {
                        c.title = updated.title.clone();
                    }
                    if let Some(d) = this.detail.as_mut().filter(|d| d.conversation.id == updated.id) {
                        d.conversation.title = updated.title;
                    }
                    this.toast("会话名称已更新", false, cx);
                    this.refresh_list(false, window, cx);
                }
                Err(e) => this.toast(e, true, cx),
            });
        })
        .detach();
    }

    fn conversation_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let c = self.conversations[i].clone();
        let id = c.id.clone();
        let direct = c.kind == "direct";
        let rooms = self.rooms_by_group.get(&id).cloned().unwrap_or_default();
        let expanded = self.expanded.as_deref() == Some(&id) && !rooms.is_empty();
        let active = self.screen == Screen::Chat && self.selected.as_deref() == Some(&id);
        let inquiries = self.open_inquiries.get(&id).copied().unwrap_or(0);
        let avatar = if let Some(f) = self.conversation_face(&id) { ui::face(&f, 35., 11., 0.) }
            else if direct { c.members.first().map(|m| { let f = self.agent_face(m); ui::face(&f, 35., 11., 1.5) }).unwrap_or_else(|| div().into_any_element()) }
            else if c.members.len() >= 2 {
                // 没自定头像的群：前两位成员的头像叠在一起（groupFace）。
                let (a, b) = (self.agent_face(&c.members[0]), self.agent_face(&c.members[1]));
                div().size(px(35.)).flex_none().relative()
                    .child(div().absolute().top_0().left_0().child(ui::face(&a, 23.8, 7.14, 2.)))
                    .child(div().absolute().top(px(11.2)).left(px(11.2)).child(ui::face(&b, 23.8, 7.14, 2.))).into_any_element()
            } else { div().size(px(35.)).flex_none().rounded(px(11.)).bg(rgba(0xffffffb3)).flex().items_center().justify_center().child(icon("group", 18., rgb(0x636c79))).into_any_element() };
        // 预览：最后一条的正文（去掉附件块）；没有就是成员副标题 / 「N 位成员 · 新的讨论」。
        let preview = { let p = data::strip_attachments(&c.preview).0.replace('\n', " "); if !p.trim().is_empty() { p } else if direct {
            c.members.first().and_then(|m| self.agents.iter().find(|a| &a.id == m)).map(|a| a.subtitle.clone()).unwrap_or_default()
        } else { format!("{} 位成员 · 新的讨论", c.members.len()) } };
        let time = (c.message_count > 0).then(|| data::hm(c.updated_at));
        let renaming_inp = self
            .renaming_conv
            .as_ref()
            .filter(|(rid, _, _, _)| rid == &id)
            .map(|(_, inp, _, _)| inp.clone());
        let id_ctx = id.clone();
        let row = div().id(("conv", i)).relative().h(px(60.)).mb(px(1.)).flex().items_center().gap(px(9.)).pl(px(9.)).pr(px(if active { 10. } else { 9. })).rounded(px(12.)).cursor_pointer()
            .when(active, |d| d.bg(self.btn.opacity(0.14)).child(div().absolute().left_0().top(px(13.)).w(px(3.)).h(px(32.)).rounded(px(3.)).bg(self.btn)))
            .when(!active, |d| d.hover(|d| d.bg(rgba(0xffffff66))))
            .on_click({ let id = id.clone(); cx.listener(move |this, _, window, cx| this.select_conversation(id.clone(), window, cx)) })
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.open_conversation_context_menu(id_ctx.clone(), ev.position, cx);
            }))
            .child(avatar)
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(match renaming_inp {
                    Some(inp) => div().id("conv-inline-rename").h(px(22.)).px(px(6.)).rounded(px(5.)).bg(rgba(0xffffffd9)).border_1().border_color(self.btn)
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(Input::new(&inp).appearance(false).text_size(px(12.5)))
                        .into_any_element(),
                    None => div().text_size(px(13.)).line_height(px(19.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).truncate().child(c.title.clone()).into_any_element(),
                })
                .child(div().mt(px(6.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x8b90a8)).truncate().child(preview)))
            // 右侧：协作问答角标（展开时不显示）+ 最后一条的时间，没有消息时是一个小灰点；展开的项目群这里让给展开钮。
            .when(!expanded, |d| d.child(div().flex_none().flex().flex_col().items_end().gap(px(5.)).text_size(px(12.)).text_color(rgb(0x98a0ab))
                .when(inquiries > 0, |d| d.child(div().px(px(6.)).rounded_full().bg(rgba(0xb5873a21)).text_size(px(11.)).line_height(px(17.)).text_color(rgb(0xb5873a)).child(format!("{inquiries} 问"))))
                .child(match time { Some(t) => div().child(t), None => div().size(px(4.)).rounded_full().bg(rgb(0xb4b9c1)) })))
            // 项目群右侧的展开钮：收起时平常看不见（opacity 0，悬停才出来），展开时是淡紫圆底、箭头朝下。
            .when(!rooms.is_empty(), |d| d.child(div().id(("expand", i)).absolute().right(px(7.)).top(px(18.)).size(px(24.)).rounded_full().flex().items_center().justify_center().cursor_pointer()
                .when(expanded, |d| d.bg(rgba(0xa598d824)).child(icon("chevron", 14., rgba(ACCENT2)).with_transformation(Transformation::rotate(percentage(0.25)))))
                .when(!expanded, |d| d.opacity(0.).hover(|d| d.opacity(1.).bg(rgba(0xffffffe6))).child(icon("chevron", 14., rgba(ACCENT2))))
                .on_click({ let id = id.clone(); cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.expanded = if this.expanded.as_deref() == Some(&id) { None } else { Some(id.clone()) }; cx.notify(); }) })));
        if !expanded { return div().child(row).into_any_element(); }
        let leader = self.leader.clone();
        let live_jobs = self.live_brain_jobs.get(&id).copied().unwrap_or(0);
        let (current, btn) = (self.module.clone(), self.btn);
        let module_on = |m: &str| active && current.as_deref() == Some(m);
        let module = |key: &'static str, glyph: &'static str, label: String, on: bool, badge: Option<Div>, cx: &mut Context<Self>| {
            let group = id.clone();
            div().id(SharedString::from(format!("{key}-{group}"))).h(px(32.)).flex().items_center().gap(px(7.)).px(px(7.)).rounded(px(8.)).text_size(px(12.)).cursor_pointer()
                .when(on, |d| d.bg(btn.opacity(0.14)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)))
                .when(!on, |d| d.text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffff73))))
                .on_click(cx.listener(move |this, _, window, cx| this.select_module(group.clone(), key.to_string(), window, cx)))
                .child(div().size(px(19.)).rounded(px(6.)).bg(rgba(0xffffff99)).flex().items_center().justify_center().text_size(px(13.)).text_color(rgba(ACCENT2)).child(glyph))
                .child(label)
                .children(badge)
        };
        let inq_badge = (inquiries > 0).then(|| div().ml_auto().px(px(6.)).rounded_full().bg(rgba(0xb5873a21)).text_size(px(11.)).line_height(px(17.)).text_color(rgb(0xb5873a)).child(inquiries.to_string()));
        let jobs_badge = (live_jobs > 0).then(|| div().ml_auto().text_size(px(11.)).text_color(rgb(0x4a9f7b)).child(format!("{live_jobs} 进行中")));
        let mut kids: Vec<AnyElement> = vec![
            module("team", "☷", "团队对话".into(), module_on("team"), None, cx).into_any_element(),
            module("inquiries", "?", "协作问答".into(), module_on("inquiries"), inq_badge, cx).into_any_element(),
            module("brain-jobs", "⇄", format!("{leader} 任务"), module_on("brain-jobs"), jobs_badge, cx).into_any_element(),
        ];
        for (r, chat) in rooms.iter().enumerate() {
            let on = module_on(&chat.agent_id);
            let f = self.agent_face(&chat.agent_id);
            let busy = data::busy_in(self.runtimes.get(crate::snapshot::base_agent(&chat.agent_id)), &chat.conversation_id);
            let name = if chat.name.is_empty() { self.global_name(&chat.agent_id) } else { chat.name.clone() };
            let (group, agent) = (id.clone(), chat.agent_id.clone());
            kids.push(div().id(("room", i * 100 + r)).h(px(32.)).flex().items_center().gap(px(7.)).px(px(7.)).rounded(px(8.)).text_size(px(12.)).cursor_pointer()
                .when(on, |d| d.bg(self.btn.opacity(0.14)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)))
                .when(!on, |d| d.text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffff73))))
                .on_click(cx.listener(move |this, _, window, cx| this.select_module(group.clone(), agent.clone(), window, cx)))
                .child(ui::face(&f, 19., 6., 1.5)).child(name)
                // 成员正在这条会话里干活：按钮色小圆点 + 一圈淡光（project-active-dot）。
                .when(busy, |d| d.child(div().ml_auto().mr(px(3.)).size(px(12.)).rounded_full().bg(rgba(0xa598d840)).flex().items_center().justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(self.btn))))
                .into_any_element());
        }
        div().mb(px(5.)).child(row)
            .child(div().mt(px(3.)).mb(px(4.)).ml(px(32.)).pl(px(9.)).border_l_1().border_color(rgba(0xa598d859)).flex().flex_col().gap(px(2.)).children(kids))
            .into_any_element()
    }
}
