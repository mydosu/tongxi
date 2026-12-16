//! 协作问答页：project_inquiries.ts + main.ts 的 refreshInquiries / renderProjectInquiries 一比一迁移。
//! 数据走 transport::invoke("project_inquiries" / "answer_project_inquiry")，并随 brain-state 推送刷新。

use std::{collections::{HashMap, HashSet}, time::Duration};

use gpui::DispatchPhase;
use gpui_kit::{
    component::input::{InputEvent, Textarea, TextareaState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;

use crate::{
    text::{Kind as TextKind, Paragraph, Span},
    transport::invoke,
    types::Inquiry,
    ui::{self, header_button, page_header, primary_button, text_button, title_block, ACCENT2, INK, LINE},
    Hub,
};

/// 忽略也是一种回答：主脑收到后不再等、不再问，按自己的判断处理（project_inquiries.ts IGNORED_ANSWER）。
pub const IGNORED_ANSWER: &str = "（用户选择忽略这个问题：不必等回答，也不要再问，按你自己的判断处理。）";

#[derive(Clone, Debug)]
pub struct InquiryResizeDrag {
    pub id: String,
    pub start_y: f32,
    pub start_h: f32,
}

#[derive(Default)]
pub struct InquiriesState {
    pub group: String,
    pub items: Vec<Inquiry>,
    pub loading: bool,
    pub load_error: Option<String>,
    pub inputs: HashMap<String, Entity<TextareaState>>,
    pub heights: HashMap<String, f32>,
    pub drag: Option<InquiryResizeDrag>,
    pub submitting: HashSet<String>,
    pub card_errors: HashMap<String, String>,
    pub background_open: HashSet<String>,
    pub answered_open: bool,
    pub focused_input: Option<String>,
    pub scroll: ScrollHandle,
    pub debounce_seq: u64,
    subscriptions: HashMap<String, Subscription>,
}

/// 窄屏折行断点：与 `styles.css:661` `@media (max-width: 640px)` 对齐（G-049）。
pub fn is_inquiry_narrow(viewport_width: f32) -> bool {
    viewport_width <= 640.0
}

/// 称呼是英文数字开头或结尾时在那一侧补个空格（src/leader.ts ld）。
pub fn ld(leader: &str, left: bool, right: bool) -> String {
    let ascii_left = left && leader.as_bytes().first().is_some_and(|b| (0x21..=0x7e).contains(b));
    let ascii_right = right && leader.as_bytes().last().is_some_and(|b| (0x21..=0x7e).contains(b));
    format!("{}{}{}", if ascii_left { " " } else { "" }, leader, if ascii_right { " " } else { "" })
}

/// 「3 小时前」「2 天前」：问题挂了多久（project_inquiries.ts ago）。
pub fn ago(at_ms: i64) -> String {
    let now_ms = chrono::Local::now().timestamp_millis();
    ago_from(now_ms, at_ms)
}

pub fn ago_from(now_ms: i64, at_ms: i64) -> String {
    let minutes = ((now_ms - at_ms) as f64 / 60_000.0).round().max(0.0) as i64;
    if minutes < 60 {
        if minutes <= 1 { "刚刚".into() } else { format!("{minutes} 分钟前") }
    } else {
        let hours = (minutes as f64 / 60.0).round() as i64;
        if hours < 24 { format!("{hours} 小时前") } else { format!("{} 天前", (hours as f64 / 24.0).round() as i64) }
    }
}

/// CSS `color-mix(in srgb, btn P%, rgb(255 255 255 / white_alpha))`。
pub fn mix_btn_white(btn: Hsla, btn_pct: f32, white_alpha: f32) -> Hsla {
    debug_assert!((0.0..=1.0).contains(&btn_pct), "mix_btn_white 收比例 0..1，不收百分数: {btn_pct}");
    let b = Rgba::from(btn);
    let p1 = btn_pct.clamp(0.0, 1.0);
    let p2 = 1.0 - p1;
    let out_a = (p1 + p2 * white_alpha).max(1e-4);
    let mix = |c: f32| ((c * p1 + 1.0 * white_alpha * p2) / out_a).clamp(0.0, 1.0);
    Rgba { r: mix(b.r), g: mix(b.g), b: mix(b.b), a: out_a.clamp(0.0, 1.0) }.into()
}

fn stamp(items: &[Inquiry]) -> Vec<(&str, &str, bool, &str)> {
    items.iter().map(|i| (i.id.as_str(), i.status.as_str(), i.seen, i.question.as_str())).collect()
}

impl Hub {
    /// 拉取指定项目群的协作问答（main.ts refreshInquiries）。
    pub fn refresh_inquiries(&mut self, group_id: String, cx: &mut Context<Self>) {
        self.start_refresh_inquiries(group_id, true, cx);
    }

    fn start_refresh_inquiries(&mut self, group_id: String, notify_now: bool, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(&group_id) && self.inquiries.group != group_id {
            self.inquiries.group = group_id.clone();
            self.inquiries.items.clear();
            self.inquiries.inputs.clear();
            self.inquiries.subscriptions.clear();
            self.inquiries.submitting.clear();
            self.inquiries.card_errors.clear();
            self.inquiries.background_open.clear();
            self.inquiries.focused_input = None;
            self.inquiries.load_error = None;
            self.inquiries.loading = true;
            if notify_now {
                cx.notify();
            }
        }
        let task = invoke::<Vec<Inquiry>>(cx, "project_inquiries", json!({ "conversationId": group_id }));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(items) => {
                    let open = items.iter().filter(|item| item.status == "open").count();
                    let count_changed = this.open_inquiries.get(&group_id).copied().unwrap_or(0) != open;
                    this.open_inquiries.insert(group_id.clone(), open);
                    if this.selected.as_deref() != Some(&group_id) {
                        if count_changed { cx.notify(); }
                        return;
                    }
                    let list_changed = stamp(&this.inquiries.items) != stamp(&items) || this.inquiries.group != group_id;
                    this.inquiries.group = group_id;
                    this.inquiries.loading = false;
                    this.inquiries.load_error = None;
                    if list_changed || this.inquiries.items.len() != items.len() {
                        // 清理已经不在 open 状态或已被撤回的卡片草稿
                        let open_ids: HashSet<&str> = items.iter().filter(|i| i.status == "open").map(|i| i.id.as_str()).collect();
                        this.inquiries.inputs.retain(|id, _| open_ids.contains(id.as_str()));
                        this.inquiries.subscriptions.retain(|id, _| open_ids.contains(id.as_str()));
                        this.inquiries.submitting.retain(|id| open_ids.contains(id.as_str()));
                        this.inquiries.card_errors.retain(|id, _| open_ids.contains(id.as_str()));
                        this.inquiries.items = items;
                        cx.notify();
                    } else if count_changed {
                        cx.notify();
                    }
                }
                Err(err) => {
                    if this.selected.as_deref() == Some(&group_id) && this.inquiries.group == group_id {
                        this.inquiries.loading = false;
                        if this.inquiries.items.is_empty() {
                            this.inquiries.load_error = Some(err);
                        }
                        cx.notify();
                    }
                }
            });
        }).detach();
    }

    /// 主脑有动静时防抖 800ms 刷新一次问答（main.ts scheduleInquiryRefresh）。
    pub fn schedule_inquiries_refresh(&mut self, group_id: String, cx: &mut Context<Self>) {
        self.inquiries.debounce_seq = self.inquiries.debounce_seq.wrapping_add(1);
        let seq = self.inquiries.debounce_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let _ = this.update(cx, |this, cx| {
                if this.inquiries.debounce_seq == seq {
                    this.refresh_inquiries(group_id, cx);
                }
            });
        }).detach();
    }

    fn ensure_inquiry_input(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some(input) = self.inquiries.inputs.get(id) {
            return input.clone();
        }
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("填写回答，可补充条件或理由；可粘贴或拖入文件")
        });
        let id_owned = id.to_string();
        let sub = cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Focus => {
                this.inquiries.focused_input = Some(id_owned.clone());
                cx.notify();
            }
            InputEvent::Blur => {
                if this.inquiries.focused_input.as_deref() == Some(&id_owned) {
                    this.inquiries.focused_input = None;
                    cx.notify();
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.inquiries.inputs.insert(id.to_string(), state.clone());
        self.inquiries.subscriptions.insert(id.to_string(), sub);
        state
    }

    fn submit_inquiry_answer(&mut self, group_id: String, inquiry_id: String, answer: String, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = answer.trim().to_string();
        if trimmed.is_empty() || self.inquiries.submitting.contains(&inquiry_id) {
            return;
        }
        self.inquiries.submitting.insert(inquiry_id.clone());
        self.inquiries.card_errors.remove(&inquiry_id);
        cx.notify();

        let is_ignore = trimmed == IGNORED_ANSWER;
        let leader_msg = if is_ignore {
            format!("已忽略，{}会按自己的判断处理", ld(&self.leader, false, true))
        } else {
            format!("已回答，{}会收到你的回答", ld(&self.leader, false, true))
        };
        let task = invoke::<Inquiry>(
            cx,
            "answer_project_inquiry",
            json!({ "conversationId": group_id, "inquiryId": inquiry_id, "answer": trimmed }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.inquiries.submitting.remove(&inquiry_id);
                match result {
                    Ok(_) => {
                        if let Some(input) = this.inquiries.inputs.get(&inquiry_id).cloned() {
                            input.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        this.inquiries.card_errors.remove(&inquiry_id);
                        this.toast(leader_msg, false, cx);
                        this.refresh_inquiries(group_id, cx);
                    }
                    Err(err) => {
                        let msg = ui::relabel(&err, &this.leader);
                        this.inquiries.card_errors.insert(inquiry_id, msg.clone());
                        this.toast(msg, true, cx);
                        this.refresh_inquiries(group_id, cx);
                    }
                }
            });
        }).detach();
    }

    pub fn inquiries_page(&mut self, narrow: bool, project: String, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let group = self.selected.clone().unwrap_or_default();
        let leader = self.leader.clone();

        if self.inquiries.group != group && !group.is_empty() {
            self.start_refresh_inquiries(group.clone(), false, cx);
        }

        let header = page_header(
            narrow,
            title_block("协作问答", format!("{project} · {}需要你确认的事项，可随时回答", ld(&leader, false, true))),
            div().flex().gap(px(8.)).child(
                header_button("project-return-team", "团队对话")
                    .on_click({
                        let group = group.clone();
                        cx.listener(move |this, _, window, cx| this.select_module(group.clone(), "team".into(), window, cx))
                    }),
            ),
        );

        let items = self.inquiries.items.clone();
        let open_items: Vec<Inquiry> = items.iter().filter(|i| i.status == "open").cloned().collect();
        let answered_items: Vec<Inquiry> = items.iter().filter(|i| i.status == "answered").cloned().collect();

        // 确保每个待答条目的输入框已创建
        let mut input_entities = Vec::with_capacity(open_items.len());
        for item in &open_items {
            input_entities.push((item.id.clone(), self.ensure_inquiry_input(&item.id, window, cx)));
        }

        let btn = self.btn;
        let card_bg = mix_btn_white(btn, 0.14, 0.45);
        let pad = if narrow { 22. } else { 26. };
        let pad_x = if narrow { 22. } else { 32. };
        let narrow_640 = is_inquiry_narrow(f32::from(window.viewport_size().width));

        let mut content = div()
            .id("inquiry-content")
            .track_scroll(&self.inquiries.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(pad_x))
            .py(px(pad))
            .child(
                div()
                    .w_full()
                    .max_w(px(880.))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .when(self.inquiries.loading && open_items.is_empty() && answered_items.is_empty(), |d| {
                        d.child(
                            div()
                                .mx_auto()
                                .my(px(48.))
                                .px(px(16.))
                                .py(px(8.))
                                .rounded_full()
                                .bg(rgba(0xffffff8f))
                                .border_1()
                                .border_color(rgba(0xffffffc7))
                                .text_size(px(13.))
                                .text_color(rgb(0x666d8c))
                                .child("正在读取…"),
                        )
                    })
                    .when_some(self.inquiries.load_error.clone().filter(|_| open_items.is_empty() && answered_items.is_empty()), |d, err| {
                        d.child(div().py(px(16.)).px(px(4.)).text_size(px(13.)).text_color(rgb(0xb0634f)).child(err))
                    })
                    .when(!self.inquiries.loading && self.inquiries.load_error.is_none() && open_items.is_empty(), |d| {
                        d.child(
                            div()
                                .my(px(4.))
                                .py(px(22.))
                                .px(px(4.))
                                .text_size(px(13.))
                                .line_height(px(23.4))
                                .text_color(rgb(0x666d8c))
                                .child(format!("暂无待确认事项。{}提出的问题集中显示在此处，不会出现在群聊中。", ld(&leader, false, true))),
                        )
                    })
                    .children(open_items.into_iter().zip(input_entities).map(|(item, (_, input))| {
                        self.inquiry_card(item, input, &group, &leader, btn, card_bg, narrow_640, cx)
                    }))
                    .when(!answered_items.is_empty(), |d| {
                        d.child(self.answered_section(answered_items, &leader, cx))
                    }),
            );

        let _ = &mut content;
        div().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK)).child(header).child(content)
    }

    #[allow(clippy::too_many_arguments)]
    fn inquiry_card(
        &mut self,
        item: Inquiry,
        input: Entity<TextareaState>,
        group: &str,
        leader: &str,
        btn: Hsla,
        card_bg: Hsla,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = item.id.clone();
        let asked_by = match item.asked_by.as_str() {
            "coordinator" => "旧调度".to_string(),
            "hub" => "同席".to_string(),
            other => self.member_name(other),
        };
        let time_text = format!("{asked_by} · {}", ago(item.created_at));
        let meanwhile = if item.reversible {
            match &item.default_choice {
                Some(choice) if !choice.is_empty() => format!("回答前默认按「{choice}」推进，可回退"),
                _ => format!("回答前按{}的判断推进，可回退", ld(leader, true, true)),
            }
        } else {
            "不可逆，回答前相关任务暂缓执行".to_string()
        };
        let tone_color = if item.reversible { rgb(0x4a9f7b) } else { rgb(0xb5873a) };
        let meanwhile_color = if item.reversible { rgb(0x666d8c) } else { rgb(0xb5873a) };

        let bg_open = self.inquiries.background_open.contains(&id);
        let submitting = self.inquiries.submitting.contains(&id);
        let current_val = input.read(cx).value().trim().to_string();
        let card_error = self.inquiries.card_errors.get(&id).cloned();
        let focused = self.inquiries.focused_input.as_deref() == Some(&id);

        let header = div()
            .flex()
            .when(narrow, |d| d.flex_col().gap(px(4.)))
            .when(!narrow, |d| d.items_baseline().justify_between().gap(px(14.)))
            .child(
                div().flex_1().min_w_0().child(
                    Paragraph::new(
                        vec![Span { text: item.question.clone(), kind: TextKind::Plain }],
                        14.5,
                        23.2,
                        rgba(INK).into(),
                    )
                    .weight(FontWeight::SEMIBOLD),
                ),
            )
            .child(div().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(time_text));

        let meanwhile_row = div()
            .flex()
            .items_center()
            .gap(px(7.))
            .text_size(px(12.5))
            .text_color(meanwhile_color)
            .child(div().size(px(6.)).flex_none().rounded_full().bg(tone_color))
            .child(meanwhile);

        let background = (!item.background.is_empty()).then(|| {
            let toggle_id = id.clone();
            let bg_fold_key = format!("inq-bg-{id}");
            let bg_group = SharedString::from(format!("inq-bg-grp-{id}"));
            let bg_body = self.motion.apply_fold_in(
                &bg_fold_key,
                div()
                    .mt(px(6.))
                    .px(px(13.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(rgba(0xffffff59))
                    .child(Paragraph::new(
                        vec![Span { text: item.background.trim().to_string(), kind: TextKind::Plain }],
                        12.5,
                        21.25,
                        rgb(0x59617d).into(),
                    )),
            );
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("inq-bg-{id}")))
                        .group(bg_group.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.5))
                        .text_color(rgb(0x666d8c))
                        .cursor_pointer()
                        .hover(|d| d.text_color(rgba(ACCENT2)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.inquiries.background_open.remove(&toggle_id) {
                                this.motion.close_fold(&format!("inq-bg-{toggle_id}"));
                            } else {
                                this.inquiries.background_open.insert(toggle_id.clone());
                                this.motion.open_fold(&format!("inq-bg-{toggle_id}"));
                            }
                            cx.notify();
                        }))
                        .child(div().text_color(rgb(0x7f86a3)).child(if bg_open { "▾" } else { "▸" }))
                        .child(div().group_hover(bg_group, |d| d.text_color(rgba(ACCENT2))).child("提问背景")),
                )
                .when(bg_open, |d| d.child(bg_body))
        });

        let options = (!item.options.is_empty()).then(|| {
            div().flex().flex_wrap().gap(px(7.)).children(item.options.iter().enumerate().map(|(idx, opt)| {
                let selected = !current_val.is_empty() && current_val == opt.trim();
                let opt_val = opt.clone();
                let input_ref = input.clone();
                div()
                    .id(SharedString::from(format!("inq-opt-{id}-{idx}")))
                    .px(px(13.))
                    .py(px(5.))
                    .rounded_full()
                    .border_1()
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(btn.opacity(0.18))
                            .border_color(btn)
                            .text_color(btn)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!selected, |d| {
                        d.bg(rgba(0xffffff73))
                            .border_color(rgba(LINE))
                            .text_color(rgb(0x4f5878))
                            .hover(|d| d.bg(btn.opacity(0.14)).border_color(transparent_black()).text_color(btn))
                    })
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let v = opt_val.clone();
                        input_ref.update(cx, |s, cx| {
                            s.set_value(v, window, cx);
                            s.focus(window, cx);
                        });
                        cx.notify();
                    }))
                    .child(opt.clone())
            }))
        });

        let group_ignore = group.to_string();
        let id_ignore = id.clone();
        let group_submit = group.to_string();
        let id_submit = id.clone();
        let input_submit = input.clone();
        let group_paste = group.to_string();
        let input_paste = input.clone();
        let hub_paste = cx.weak_entity();
        let box_h = self.inquiries.heights.get(&id).copied().unwrap_or(42.0).clamp(40.0, 260.0);
        let resize_active = self.inquiries.drag.as_ref().is_some_and(|d| d.id == id);

        let answer_textarea = Textarea::new(&input)
            .appearance(false)
            .min_h(px((box_h - 12.0).max(26.0)))
            .max_h(px((box_h - 12.0).max(160.0)))
            .on_paste(move |clipboard, window, cx| {
                let Some(hub) = hub_paste.upgrade() else {
                    return false;
                };
                let mut handled = false;
                let _ = hub.update(cx, |this, cx| {
                    handled = this.paste_clipboard_for_answer(
                        group_paste.clone(),
                        input_paste.clone(),
                        clipboard,
                        window,
                        cx,
                    );
                });
                handled
            });

        let group_drop = group.to_string();
        let input_drop = input.clone();
        let id_resize = id.clone();
        let hub_resize = cx.weak_entity();

        let resize_grip = div()
            .id(SharedString::from(format!("inq-resize-{id}")))
            .absolute()
            .right(px(3.))
            .bottom(px(3.))
            .size(px(12.))
            .cursor_ns_resize()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.inquiries.drag = Some(InquiryResizeDrag {
                    id: id_resize.clone(),
                    start_y: f32::from(ev.position.y),
                    start_h: box_h,
                });
                cx.notify();
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if resize_active {
                            let hm = hub_resize.clone();
                            let hu = hub_resize.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = hm.update(cx, |this, cx| {
                                        if let Some(drag) = this.inquiries.drag.as_ref() {
                                            let next_h = (drag.start_h + f32::from(ev.position.y) - drag.start_y).clamp(40.0, 260.0);
                                            this.inquiries.heights.insert(drag.id.clone(), next_h);
                                            cx.notify();
                                        }
                                    });
                                    window.refresh();
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = hu.update(cx, |this, cx| {
                                        if this.inquiries.drag.take().is_some() {
                                            cx.notify();
                                        }
                                    });
                                    window.refresh();
                                }
                            });
                        }
                        // 两条斜线构成 resize: vertical 右下角拖拽把手（对齐 Chromium 浏览器默认样式）
                        let x1 = f32::from(bounds.origin.x + bounds.size.width) - 1.5;
                        let y1 = f32::from(bounds.origin.y + bounds.size.height) - 1.5;
                        let stroke = rgb(0x8e95ae);
                        for offset in [4.0f32, 8.0] {
                            let mut pb = PathBuilder::stroke(px(1.1));
                            pb.move_to(point(px(x1 - offset), px(y1)));
                            pb.line_to(point(px(x1), px(y1 - offset)));
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, stroke);
                            }
                        }
                    },
                )
                .size_full(),
            );

        let answer_row = div()
            .id(SharedString::from(format!("inq-form-{id}")))
            .flex()
            .when(narrow, |d| d.flex_col().items_stretch().gap(px(8.)))
            .when(!narrow, |d| d.items_end().gap(px(8.)))
            .rounded(px(10.))
            .border_1()
            .border_color(transparent_black())
            .drag_over::<ExternalPaths>(|d, _, _, _| {
                d.border_2()
                    .border_dashed()
                    .border_color(rgb(0x8aa0bd))
                    .bg(rgba(0xffffff66))
            })
            .on_drop::<ExternalPaths>(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                this.stage_external_paths_for_answer(
                    group_drop.clone(),
                    input_drop.clone(),
                    paths.paths().to_vec(),
                    window,
                    cx,
                );
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(box_h))
                    .pl(px(10.))
                    .pr(px(16.))
                    .py(px(6.))
                    .rounded(px(11.))
                    .bg(rgba(0xffffffd1))
                    .border_1()
                    .border_color(if focused { btn } else { rgba(LINE).into() })
                    .text_size(px(13.))
                    .text_color(rgb(0x444c66))
                    .child(answer_textarea)
                    .child(resize_grip),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        text_button(SharedString::from(format!("inq-ignore-{id}")), "忽略")
                            .when(submitting, |d| d.opacity(0.55))
                            .when(!submitting, |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    this.submit_inquiry_answer(group_ignore.clone(), id_ignore.clone(), IGNORED_ANSWER.into(), window, cx);
                                }))
                            }),
                    )
                    .child(
                        primary_button(
                            SharedString::from(format!("inq-submit-{id}")),
                            btn,
                            if submitting { "提交中…" } else { "回答" },
                            submitting,
                        )
                        .px(px(18.))
                        .when(!submitting, |d| {
                            d.on_click(cx.listener(move |this, _, window, cx| {
                                let text = input_submit.read(cx).value().to_string();
                                if text.trim().is_empty() {
                                    input_submit.update(cx, |s, cx| s.focus(window, cx));
                                    return;
                                }
                                this.submit_inquiry_answer(group_submit.clone(), id_submit.clone(), text, window, cx);
                            }))
                        }),
                    ),
            );

        div()
            .id(SharedString::from(format!("inquiry-card-{id}")))
            .rounded(px(12.))
            .bg(card_bg)
            .px(px(20.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(header)
            .child(meanwhile_row)
            .children(background)
            .children(options)
            .child(answer_row)
            .when_some(card_error, |d, err| {
                d.child(Paragraph::new(vec![Span { text: err, kind: TextKind::Plain }], 12., 19., rgb(0xb0634f).into()))
            })
            .into_any_element()
    }

    fn answered_section(&mut self, answered: Vec<Inquiry>, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.inquiries.answered_open;
        let count = answered.len();
        let list_el = self.motion.apply_fold_in(
            "inq-answered",
            div().mt(px(4.)).flex().flex_col().gap(px(8.)).children(answered.into_iter().map(|item| {
                let answer_text = match item.answer.as_deref() {
                    Some(IGNORED_ANSWER) => "已忽略".to_string(),
                    Some(a) => a.to_string(),
                    None => String::new(),
                };
                let time_part = item.answered_at.map(ago).unwrap_or_default();
                let delivery = if item.seen {
                    format!(" · {}已收到", ld(leader, false, true))
                } else {
                    format!(" · 待送达{}", ld(leader, true, false))
                };
                div()
                    .rounded(px(12.))
                    .bg(rgba(0xffffff4d))
                    .px(px(14.))
                    .py(px(11.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        Paragraph::new(
                            vec![Span { text: item.question, kind: TextKind::Plain }],
                            12.5,
                            20.0,
                            rgb(0x4f5878).into(),
                        )
                        .weight(FontWeight::SEMIBOLD),
                    )
                    .child(Paragraph::new(
                        vec![Span { text: answer_text, kind: TextKind::Plain }],
                        12.5,
                        20.0,
                        rgba(INK).into(),
                    ))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(format!("{time_part}{delivery}")))
            })),
        );
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("inquiry-answered-toggle")
                    .group("inq-ans-grp")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(8.))
                    .text_size(px(13.))
                    .text_color(rgb(0x666d8c))
                    .cursor_pointer()
                    .hover(|d| d.text_color(rgba(ACCENT2)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.inquiries.answered_open = !this.inquiries.answered_open;
                        if this.inquiries.answered_open {
                            this.motion.open_fold("inq-answered");
                        } else {
                            this.motion.close_fold("inq-answered");
                        }
                        cx.notify();
                    }))
                    .child(div().text_color(rgb(0x7f86a3)).child(if open { "▾" } else { "▸" }))
                    .child(div().group_hover("inq-ans-grp", |d| d.text_color(rgba(ACCENT2))).child(format!("已回答（{count}）"))),
            )
            .when(open, |d| d.child(list_el))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ago_from, ld, IGNORED_ANSWER};
    use crate::types::Inquiry;

    #[test]
    fn leader_spacing_matches_ts() {
        assert_eq!(ld("Leader", false, false), "Leader");
        assert_eq!(ld("Leader", true, false), " Leader");
        assert_eq!(ld("Leader", false, true), "Leader ");
        assert_eq!(ld("Leader", true, true), " Leader ");
        assert_eq!(ld("主脑", true, true), "主脑");
    }

    #[test]
    fn ago_formats_minutes_hours_days() {
        let now = 1_700_000_000_000i64;
        assert_eq!(ago_from(now, now - 30_000), "刚刚");
        assert_eq!(ago_from(now, now - 5 * 60_000), "5 分钟前");
        assert_eq!(ago_from(now, now - 3 * 3600_000), "3 小时前");
        assert_eq!(ago_from(now, now - 48 * 3600_000), "2 天前");
    }

    #[test]
    fn inquiry_narrow_breakpoint_is_640() {
        assert!(super::is_inquiry_narrow(640.0));
        assert!(super::is_inquiry_narrow(480.0));
        assert!(!super::is_inquiry_narrow(641.0));
        assert!(!super::is_inquiry_narrow(960.0));
    }

    #[test]
    fn inquiry_json_deserializes_with_defaults() {
        let raw = r#"[
            {
                "id": "inq-1",
                "conversation_id": "room-1",
                "key": "auth-mode",
                "asked_by": "claude-win-brain",
                "question": "选择登录方式？",
                "background": "需要确定是否支持 OAuth",
                "options": ["仅 Token", "OAuth + Token"],
                "default_choice": "仅 Token",
                "reversible": true,
                "status": "open",
                "seen": false,
                "created_at": 1700000000000
            },
            {
                "id": "inq-2",
                "conversation_id": "room-1",
                "key": "drop-old",
                "asked_by": "hub",
                "question": "删旧库吗",
                "reversible": false,
                "status": "answered",
                "answer": "（用户选择忽略这个问题：不必等回答，也不要再问，按你自己的判断处理。）",
                "seen": true,
                "created_at": 1699990000000,
                "answered_at": 1699995000000
            }
        ]"#;
        let items: Vec<Inquiry> = serde_json::from_str(raw).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].options, vec!["仅 Token", "OAuth + Token"]);
        assert_eq!(items[0].default_choice.as_deref(), Some("仅 Token"));
        assert!(items[0].reversible);
        assert_eq!(items[1].answer.as_deref(), Some(IGNORED_ANSWER));
        assert!(items[1].seen);
        assert!(!items[1].reversible);
    }
}
