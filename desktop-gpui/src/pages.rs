//! 主区的其余几页：团队对话、私聊 / 群聊、成员与服务，以及交给 Antigravity 做的协作问答、Leader 任务（这里只留入口和页头）。

use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{ui::{header_button, page_header, title_block, INK}, Hub};

/// 只有一行字的页（启动中、出错）：main.ts 的 .loading / .no-selection。
pub fn message_page(title: &str, text: String) -> Div {
    div().flex_1().min_w_0().h_full().flex().flex_col().items_center().justify_center().gap(px(10.)).text_color(rgba(INK))
        .when(!title.is_empty(), |d| d.child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string())))
        .child(div().px(px(14.)).py(px(6.)).rounded_full().bg(rgba(0xffffff8c)).text_size(px(12.)).text_color(rgb(0x666d8c)).child(text))
}

fn project_name(hub: &Hub) -> String { hub.detail.as_ref().and_then(|d| d.project.as_ref()).map(|p| p.name.clone()).unwrap_or_default() }

/// 占位页：页头照网页版写好，正文留给负责这页的成员。
fn placeholder(hub: &mut Hub, narrow: bool, title: String, subtitle: String, cx: &mut Context<Hub>) -> Div {
    let group = hub.selected.clone().unwrap_or_default();
    div().flex_1().min_w_0().h_full().flex().flex_col()
        .child(page_header(narrow, title_block(title, subtitle), div().flex().gap(px(8.))
            .child(header_button("project-return-team", "团队对话").on_click(cx.listener(move |this, _, window, cx| this.select_module(group.clone(), "team".into(), window, cx))))))
        .child(message_page("", "这一页正在迁移".into()))
}

/// 协作问答（project_inquiries.ts 的页头）。正文由 Antigravity 做。
pub fn inquiries(hub: &mut Hub, narrow: bool, cx: &mut Context<Hub>) -> Div {
    let (project, ld) = (project_name(hub), hub.leader.clone());
    placeholder(hub, narrow, "协作问答".into(), format!("{project} · {ld}需要你确认的事项，可随时回答"), cx)
}

/// Leader 任务（project_brain_jobs.ts 的页头）。正文由 Antigravity 做。
pub fn brain_jobs(hub: &mut Hub, narrow: bool, cx: &mut Context<Hub>) -> Div {
    let (project, ld) = (project_name(hub), hub.leader.clone());
    placeholder(hub, narrow, format!("{ld}任务"), format!("{project} · {ld}的计划与分配给成员的任务"), cx)
}

/// 成员与服务（main.ts 的 renderServices）。
pub fn services(_hub: &mut Hub, narrow: bool, _cx: &mut Context<Hub>) -> Div {
    div().flex_1().min_w_0().h_full().flex().flex_col()
        .child(page_header(narrow, title_block("成员与服务", ""), div()))
        .child(message_page("", "这一页正在迁移".into()))
}

/// 团队对话（main.ts 的 renderTeamFeed）。
pub fn team(hub: &mut Hub, narrow: bool, _window: &mut Window, cx: &mut Context<Hub>) -> Div {
    let title = hub.detail.as_ref().map(|d| d.conversation.title.clone()).unwrap_or_default();
    placeholder(hub, narrow, title, "团队对话".into(), cx)
}

/// 私聊 / 群聊（main.ts 的 renderChat）。
pub fn chat(hub: &mut Hub, narrow: bool, _window: &mut Window, _cx: &mut Context<Hub>) -> Div {
    let title = hub.detail.as_ref().map(|d| d.conversation.title.clone()).unwrap_or_default();
    div().flex_1().min_w_0().h_full().flex().flex_col()
        .child(page_header(narrow, title_block(title, ""), div()))
        .child(message_page("", "这一页正在迁移".into()))
}
