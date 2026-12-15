//! 主区的其余几页路由入口：团队对话、私聊 / 群聊、成员与服务、协作问答、Leader 任务。

use std::f32::consts::TAU;

use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    ui::{primary_button, ACCENT2, INK},
    Hub,
};

/// 只有一行字的页（启动中、出错）：main.ts 的 .loading / .no-selection。
#[allow(dead_code)]
pub fn message_page(title: &str, text: String) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .text_color(rgba(INK))
        .when(!title.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            )
        })
        .child(
            div()
                .px(px(14.))
                .py(px(6.))
                .rounded_full()
                .bg(rgba(0xffffff8c))
                .text_size(px(12.))
                .text_color(rgb(0x666d8c))
                .child(text),
        )
}

/// 等待加载胶囊页（`.wait-pill`：左侧 12px 淡紫旋转加载环 + 玻璃描边阴影，theme.css:918-923，G-032）。
pub fn wait_page(text: String, spin_01: f32) -> Div {
    let spinner = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
            let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
            let r = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) * 0.5 - 1.5).max(3.0);
            // 淡紫底环
            let mut track = PathBuilder::stroke(px(1.6));
            for i in 0..=24 {
                let a = (i as f32 / 24.0) * TAU;
                let pt = point(px(cx + r * a.cos()), px(cy + r * a.sin()));
                if i == 0 {
                    track.move_to(pt);
                } else {
                    track.line_to(pt);
                }
            }
            if let Ok(path) = track.build() {
                window.paint_path(path, rgba(0xa598d840));
            }
            // 旋转前景弧（约 110°）
            let start = spin_01 * TAU;
            let sweep = TAU * 0.32;
            let mut arc = PathBuilder::stroke(px(1.8));
            for i in 0..=12 {
                let a = start + (i as f32 / 12.0) * sweep;
                let pt = point(px(cx + r * a.cos()), px(cy + r * a.sin()));
                if i == 0 {
                    arc.move_to(pt);
                } else {
                    arc.line_to(pt);
                }
            }
            if let Ok(path) = arc.build() {
                window.paint_path(path, rgba(ACCENT2));
            }
        },
    )
    .size(px(12.))
    .flex_none();

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_color(rgba(INK))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(8.))
                .rounded_full()
                .bg(rgba(0xffffffa6))
                .border_1()
                .border_color(rgba(0xffffffe6))
                .shadow(vec![BoxShadow {
                    color: rgba(0x50568c14).into(),
                    offset: point(px(0.), px(4.)),
                    blur_radius: crate::ui::css_blur(16.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .text_size(px(12.5))
                .text_color(rgb(0x666d8c))
                .child(spinner)
                .child(text),
        )
}

/// 启动失败页（main.ts:3211：标题 + 错误详情 + 「重试」主按钮，G-002）。
pub fn error_page_with_retry(
    title: &str,
    text: String,
    btn: Hsla,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .px(px(24.))
        .text_color(rgba(INK))
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string()),
        )
        .child(
            div()
                .max_w(px(520.))
                .px(px(14.))
                .py(px(8.))
                .rounded(px(10.))
                .bg(rgba(0xffffff8c))
                .text_size(px(12.5))
                .text_color(rgb(0x666d8c))
                .child(text),
        )
        .child(primary_button("retry-boot", btn, "重试", false).on_click(on_retry))
}

fn project_name(hub: &Hub) -> String {
    hub.detail
        .as_ref()
        .and_then(|d| d.project.as_ref())
        .map(|p| p.name.clone())
        .unwrap_or_default()
}

/// 协作问答（project_inquiries.ts）。
pub fn inquiries(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    let project = project_name(hub);
    hub.inquiries_page(narrow, project, window, cx)
}

/// Leader 任务（project_brain_jobs.ts）。
pub fn brain_jobs(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    let project = project_name(hub);
    hub.brain_jobs_page(narrow, project, window, cx)
}

/// 成员与服务（main.ts 的 renderServices）。
pub fn services(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    hub.services_page(narrow, window, cx)
}

/// 团队对话（main.ts 的 renderTeamFeed / syncProjectTeamTimeline）。
pub fn team(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    crate::team::page(hub, narrow, window, cx)
}

/// 私聊 / 群聊（main.ts 的 renderChat）。
pub fn chat(hub: &mut Hub, narrow: bool, window: &mut Window, cx: &mut Context<Hub>) -> Div {
    crate::chat::page(hub, narrow, window, cx)
}
