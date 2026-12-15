//! 侧栏（main.ts 的 app 骨架 + renderList）。数值取自 Chromium 里跑真实 CSS 的计算样式（tools/gen_ref.py）。

use std::{cell::RefCell, rc::Rc, time::Instant};

use gpui_kit::{
    component::input::{Input, InputEvent, InputState, SelectAll},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;

use crate::{
    chat, data, inquiries, motion, services_page,
    text::Paragraph,
    transport::invoke,
    types::Conversation,
    ui::{self, icon, ACCENT2, INK, LINE},
    Filter, Hub, Screen,
};

const RENAME_MAX_CHARS: usize = 80;
const ROW_H: f32 = 60.0;
const DRAG_THRESHOLD_PX: f32 = 5.0;
const AUTO_SCROLL_EDGE_PX: f32 = 28.0;
const AUTO_SCROLL_STEP_PX: f32 = 12.0;

#[derive(Clone, Debug, Default)]
struct DragReorderState {
    from_id: String,
    start_y: f32,
    active: bool,
    hover_id: Option<String>,
    after: bool,
    suppress_next_click: bool,
}

thread_local! {
    static SIDEBAR_DRAG: RefCell<Option<DragReorderState>> = const { RefCell::new(None) };
}

fn current_drag() -> Option<DragReorderState> {
    SIDEBAR_DRAG.with(|s| s.borrow().clone())
}

/// 侧栏宽：theme.css 默认 252，窗口 ≤1120 时 236。
pub fn width(window_w: f32) -> f32 { if window_w <= 1120.0 { 236.0 } else { 252.0 } }

/// 纯顺序计算：把 `from_id` 放到 `to_id` 前面或后面，保留当前过滤外会话的相对槽位（G-008）。
pub fn compute_reordered_ids(
    all_ids: &[String],
    visible_ids: &[String],
    from_id: &str,
    to_id: &str,
    after: bool,
) -> Option<Vec<String>> {
    if from_id == to_id {
        return None;
    }
    let from_vis = visible_ids.iter().position(|id| id == from_id)?;
    let mut reordered_vis: Vec<String> = visible_ids.to_vec();
    let moved = reordered_vis.remove(from_vis);
    let to_vis = reordered_vis.iter().position(|id| id == to_id)?;
    let insert_at = if after { to_vis + 1 } else { to_vis };
    reordered_vis.insert(insert_at, moved);
    if reordered_vis == visible_ids {
        return None;
    }
    let mut vis_iter = reordered_vis.into_iter();
    let visible_set: std::collections::HashSet<&str> =
        visible_ids.iter().map(String::as_str).collect();
    let result: Vec<String> = all_ids
        .iter()
        .map(|id| {
            if visible_set.contains(id.as_str()) {
                vis_iter.next().unwrap_or_else(|| id.clone())
            } else {
                id.clone()
            }
        })
        .collect();
    (result != all_ids).then_some(result)
}

/// `.project-expand svg`（styles.css:103）：16 视图里的 M6 3.5 → 10.5 8 → 6 12.5、描边 1.7、圆头。
/// 直接按 px 画（描边 1.5px ≈ 1.7 × 14/16），`rotated` 时绕中心转 90°（展开态箭头朝下）。
/// 走 canvas 而不是 ui::icon 是因为图标资源统一 24 视图、描边 1.6，缩到 14px 只剩 0.93px，比 Tauri 细一截。
fn chevron_icon(size: f32, rotated: bool, color: impl Into<Hsla>) -> AnyElement {
    let color: Hsla = color.into();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let s = f32::from(bounds.size.width) / 16.0;
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let (cx, cy) = (ox + 8.0 * s, oy + 8.0 * s);
            let (sin, cos) = if rotated { (1.0_f32, 0.0_f32) } else { (0.0, 1.0) };
            let mut pb = PathBuilder::stroke(px(1.5));
            for (i, (x, y)) in [(6.0_f32, 3.5_f32), (10.5, 8.0), (6.0, 12.5)].into_iter().enumerate() {
                let (dx, dy) = (x * s - 8.0 * s, y * s - 8.0 * s);
                let p = point(px(cx + dx * cos - dy * sin), px(cy + dx * sin + dy * cos));
                if i == 0 {
                    pb.move_to(p);
                } else {
                    pb.line_to(p);
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size))
    .flex_none()
    .into_any_element()
}

type BoundsCell = Rc<RefCell<Option<Bounds<Pixels>>>>;

/// 包装侧栏会话列表：prepaint 先让所有卡片与子栏行完成布局并回写列表内容坐标下的真实 `Bounds`，
/// paint 时在列表项之前（z-index: 0）绘制双层滑块，彻底消除子栏 padding 偏移与 DPI 取整误差。
struct GliderHost {
    list: AnyElement,
    glider: motion::SidebarGlider,
    card_bounds: BoundsCell,
    module_bounds: BoundsCell,
    now: Instant,
    color: Hsla,
    bar_color: Hsla,
}

impl Element for GliderHost {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.list.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, list_bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        self.list.prepaint(window, cx);
        let rel = |b: Bounds<Pixels>| motion::GliderRect {
            x: f32::from(b.origin.x - list_bounds.origin.x),
            y: f32::from(b.origin.y - list_bounds.origin.y),
            w: f32::from(b.size.width),
            h: f32::from(b.size.height),
        };
        if let Some(b) = *self.card_bounds.borrow() {
            self.glider.commit_measured_target(motion::LEVEL_CARD, rel(b), self.now);
        }
        if let Some(b) = *self.module_bounds.borrow() {
            self.glider.commit_measured_target(motion::LEVEL_MODULE, rel(b), self.now);
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, list_bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let mut paint_rect = |level: usize, radius: f32, with_bar: bool| {
            if !self.glider.is_gliding(level, self.now) {
                return;
            }
            let Some(r) = self.glider.rect(level, self.now) else {
                return;
            };
            let bounds = Bounds {
                origin: point(list_bounds.origin.x + px(r.x), list_bounds.origin.y + px(r.y)),
                size: size(px(r.w), px(r.h)),
            };
            window.paint_quad(fill(bounds, self.color).corner_radii(px(radius)));
            if with_bar {
                let bar = Bounds {
                    origin: point(bounds.origin.x, bounds.origin.y + px(13.)),
                    size: size(px(3.), px((r.h - 26.0).max(0.0))),
                };
                window.paint_quad(fill(bar, self.bar_color).corner_radii(px(3.)));
            }
        };
        paint_rect(motion::LEVEL_CARD, 12.0, true);
        paint_rect(motion::LEVEL_MODULE, 8.0, false);
        self.list.paint(window, cx);
    }
}

fn capture_bounds<D: ParentElement>(d: D, cell: BoundsCell) -> D {
    d.child(
        canvas(
            move |bounds, _, _| {
                *cell.borrow_mut() = Some(bounds);
            },
            |_, _, _, _| (),
        )
        .absolute()
        .inset_0(),
    )
}

impl Hub {
    pub fn sidebar(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_lowercase();
        let filter = self.filter;
        let booted = self.booted;
        let visible: Vec<usize> = (0..self.conversations.len())
            .filter(|&i| {
                let c = &self.conversations[i];
                (filter == Filter::All || (filter == Filter::Direct) == (c.kind == "direct"))
                    && (query.is_empty()
                        || c.title.to_lowercase().contains(&query)
                        || c.preview.to_lowercase().contains(&query))
            })
            .collect();
        let has_visible = !visible.is_empty();
        let visible_ids: Vec<String> = visible
            .iter()
            .map(|&i| self.conversations[i].id.clone())
            .collect();

        // 计算滑块（LEVEL_CARD / LEVEL_MODULE）两层目标标识与估算坐标（列表内容坐标，G-026）。
        // 切换瞬间由 begin_target 进入滑行，随后 GliderHost::prepaint 用真实 Bounds 精确收口。
        let now = self.motion.now();
        let card_w = (width - 24.0).max(160.0);
        let module_w = (width - 24.0 - 42.0).max(120.0);
        let mut y_acc: f32 = 4.0;
        let mut card_target: Option<(String, motion::GliderRect)> = None;
        let mut module_target: Option<(String, motion::GliderRect)> = None;
        for &i in &visible {
            let id = &self.conversations[i].id;
            let rooms = self.rooms_by_group.get(id).map(Vec::as_slice).unwrap_or(&[]);
            let expanded = self.expanded.as_deref() == Some(id.as_str()) && !rooms.is_empty();
            let active = self.screen == Screen::Chat && self.selected.as_deref() == Some(id.as_str());
            if active {
                card_target = Some((
                    id.clone(),
                    motion::GliderRect { x: 0.0, y: y_acc, w: card_w, h: ROW_H },
                ));
                if expanded {
                    let mod_key = match self.module.as_deref() {
                        Some("team") | None => Some(("team", 0usize)),
                        Some("inquiries") => Some(("inquiries", 1)),
                        Some("brain-jobs") => Some(("brain-jobs", 2)),
                        Some(agent) => rooms.iter().position(|r| r.agent_id == agent).map(|k| (agent, k + 3)),
                    };
                    if let Some((mkey, ix)) = mod_key {
                        module_target = Some((
                            format!("{id}:{mkey}"),
                            motion::GliderRect {
                                x: 42.0,
                                y: y_acc + ROW_H + 1.0 + 3.0 + (ix as f32 * 34.0),
                                w: module_w,
                                h: 32.0,
                            },
                        ));
                    }
                }
            }
            let extra = if expanded {
                let count = 3 + rooms.len();
                3.0 + (count as f32 * 32.0) + ((count - 1) as f32 * 2.0) + 4.0 + 5.0
            } else {
                0.0
            };
            y_acc += ROW_H + 1.0 + extra;
        }
        match card_target {
            Some((key, est)) => self.motion.glider.begin_target(motion::LEVEL_CARD, &key, est, now),
            None => self.motion.glider.clear_target(motion::LEVEL_CARD),
        }
        match module_target {
            Some((key, est)) => self.motion.glider.begin_target(motion::LEVEL_MODULE, &key, est, now),
            None => self.motion.glider.clear_target(motion::LEVEL_MODULE),
        }

        let card_bounds_cell: BoundsCell = Rc::new(RefCell::new(None));
        let module_bounds_cell: BoundsCell = Rc::new(RefCell::new(None));
        let drag_snapshot = current_drag();
        let items: Vec<AnyElement> = visible
            .iter()
            .map(|&i| self.conversation_row(i, &drag_snapshot, &card_bounds_cell, &module_bounds_cell, cx))
            .collect();
        if !self.first_scroll_done() {
            self.scroll_sidebar_once(window);
        }
        let connected = self
            .agents
            .iter()
            .filter(|a| self.runtimes.get(&a.id).is_some_and(|r| r.connection == "connected"))
            .count();
        let muted = rgb(0x8d949e);
        let has_update = self.services.app_update.is_some();
        let update_tip: SharedString = self
            .services
            .app_update
            .as_ref()
            .map(|u| SharedString::from(format!("发现新版本 v{}，点击查看并更新", u.version)))
            .unwrap_or_else(|| SharedString::from("检查更新"));
        let search_focused = booted && self.search.focus_handle(cx).is_focused(window);
        // theme.css:1122 是 color-mix(in srgb, var(--btn) 14%, rgb(255 255 255 / .45))；
        // mix_btn_white 收的是比例（内部 clamp 0..1），传 14.0 会被夹成 100% → 实心紫底，正是 v4 审图 01 看到的那个。
        let notice_bg = inquiries::mix_btn_white(self.btn, 0.14, 0.45);
        let sidebar_scroll_for_move = self.sidebar_scroll.clone();
        let visible_ids_for_up = visible_ids;

        div()
            .id("sidebar")
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .pt(px(16.))
            .px(px(12.))
            .border_r_1()
            .border_color(rgba(LINE))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.finish_drag_reorder(&visible_ids_for_up, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    let was_dragging = SIDEBAR_DRAG.with(|s| {
                        let mut b = s.borrow_mut();
                        let was = b.as_ref().is_some_and(|d| d.active);
                        *b = None;
                        was
                    });
                    if was_dragging {
                        cx.notify();
                    }
                }),
            )
            // 顶部：logo+标题、弹性拖动占位在版本按钮前（G-035），版本按钮紧挨「+」且不挂 Drag。
            .child(
                div()
                    .id("brand")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pt(px(2.))
                    .px(px(6.))
                    .pb(px(16.))
                    .child(
                        div()
                            .id("brand-drag")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .window_control_area(WindowControlArea::Drag)
                            .tooltip(ui::hover_tip("拖动窗口，双击最大化"))
                            .child(img(self.brand.clone()).size(px(34.)).flex_none())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(Paragraph::letters(
                                        "同席",
                                        19.,
                                        23.75,
                                        3.,
                                        FontWeight::BOLD,
                                        vec![rgb(0x5a6290).into(), rgb(0x7f74b4).into()],
                                    ))
                                    .child(div().mt(px(6.)).child(Paragraph::letters(
                                        "AGENT HUB",
                                        8.5,
                                        12.,
                                        2.7,
                                        FontWeight::NORMAL,
                                        vec![rgb(0x898e94).into()],
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .id("brand-drag-spacer")
                            .flex_1()
                            .h(px(34.))
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(
                        div()
                            .id("app-version")
                            .px(px(5.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(if has_update {
                                self.btn.opacity(0.45)
                            } else {
                                rgba(0xffffff00).into()
                            })
                            .text_size(px(11.))
                            .text_color(if has_update {
                                self.btn
                            } else {
                                rgb(0x8f949b).into()
                            })
                            .when(has_update, |d| d.bg(self.btn.opacity(0.14)))
                            .when(!booted, |d| d.opacity(0.45))
                            .when(booted, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffff8c))))
                            .tooltip(ui::hover_tip(update_tip))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.booted {
                                    return;
                                }
                                if let Some(update) = this.services.app_update.clone() {
                                    this.services.app_update_modal = Some(services_page::AppUpdateModal {
                                        update,
                                        busy: false,
                                        error: String::new(),
                                    });
                                    cx.notify();
                                } else {
                                    this.check_app_update_cmd(cx);
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(if self.info.version.is_empty() {
                                        "…".to_string()
                                    } else {
                                        self.info.version.clone()
                                    })
                                    .when(has_update, |d| {
                                        d.child(div().size(px(5.)).rounded_full().bg(rgba(ACCENT2)))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("new-conversation")
                            .size(px(32.))
                            .flex_none()
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!booted, |d| d.opacity(0.45))
                            .when(booted, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffff99))))
                            .tooltip(ui::hover_tip("新建会话"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.booted {
                                    this.open_new_conversation(window, cx);
                                }
                            }))
                            .child(icon("plus", 19., rgb(0x7f74b4))),
                    ),
            )
            .child(
                div()
                    .id("search-box")
                    .h(px(37.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(10.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if search_focused {
                        self.btn
                    } else {
                        rgba(0xffffff00).into()
                    })
                    .bg(rgba(0xffffff59))
                    .when(!booted, |d| {
                        d.opacity(0.45)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    })
                    .when(booted, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.search_box_pressed = true;
                                this.search.update(cx, |s, cx| s.focus(window, cx));
                            }),
                        )
                    })
                    .child(icon("search", 15., rgb(0x828891)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .child(Input::new(&self.search).appearance(false).text_size(px(12.))),
                    )
                    .child(
                        div()
                            .id("search-kbd")
                            .text_size(px(8.))
                            .font_family("Consolas")
                            .text_color(rgb(0x9298a0))
                            .tooltip(ui::hover_tip("快捷键 Ctrl+K 聚焦搜索"))
                            .child("Ctrl K"),
                    ),
            )
            .child(
                div()
                    .mt(px(8.))
                    .p(px(3.))
                    .gap(px(3.))
                    .rounded(px(11.))
                    .flex()
                    .when(!booted, |d| d.opacity(0.45))
                    .children(
                        [(Filter::All, "全部"), (Filter::Direct, "私聊"), (Filter::Group, "群聊")]
                            .into_iter()
                            .map(|(f, label)| {
                                let on = self.filter == f;
                                div()
                                    .id(label)
                                    .flex_1()
                                    .h(px(25.))
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.))
                                    .when(booted, |d| d.cursor_pointer())
                                    .text_color(if on {
                                        rgb(0x4b5373)
                                    } else {
                                        rgb(0x797f88)
                                    })
                                    .when(on, |d| d.bg(self.btn.opacity(0.14)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.booted {
                                            this.filter = f;
                                            cx.notify();
                                        }
                                    }))
                                    .child(label)
                            }),
                    ),
            )
            .child(
                div()
                    .mt(px(18.))
                    .mx(px(6.))
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .h(px(17.))
                    .child(Paragraph::letters(
                        if self.archived_filter {
                            "归档会话"
                        } else {
                            "最近会话"
                        },
                        12.,
                        17.,
                        0.6,
                        FontWeight::NORMAL,
                        vec![muted.into()],
                    ))
                    .child(
                        div()
                            .id("archive-filter")
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .text_size(px(10.))
                            .text_color(if self.archived_filter {
                                rgb(0x4b5373)
                            } else {
                                muted
                            })
                            .when(self.archived_filter, |d| d.bg(self.btn.opacity(0.14)))
                            .when(!booted, |d| d.opacity(0.45))
                            .when(booted, |d| d.hover(|d| d.bg(rgba(0xffffff8c))).cursor_pointer())
                            .tooltip(ui::hover_tip(if self.archived_filter {
                                "返回最近会话"
                            } else {
                                "查看归档会话"
                            }))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if !this.booted {
                                    return;
                                }
                                this.archived_filter = !this.archived_filter;
                                this.refresh_list(false, window, cx);
                                cx.notify();
                            }))
                            .child(icon(
                                "archive",
                                13.,
                                if self.archived_filter {
                                    Hsla::from(rgb(0x4b5373))
                                } else {
                                    Hsla::from(muted)
                                },
                            ))
                            .child("归档"),
                    ),
            )
            .child(
                div()
                    .id("conversations")
                    .track_scroll(&self.sidebar_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .mx(px(-7.))
                    .px(px(7.))
                    .on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
                        let y: f32 = ev.position.y.into();
                        let updated = SIDEBAR_DRAG.with(|s| {
                            let mut b = s.borrow_mut();
                            let Some(d) = b.as_mut() else {
                                return false;
                            };
                            if !d.active && (y - d.start_y).abs() > DRAG_THRESHOLD_PX {
                                d.active = true;
                                d.suppress_next_click = true;
                                return true;
                            }
                            false
                        });
                        let is_active = SIDEBAR_DRAG.with(|s| s.borrow().as_ref().is_some_and(|d| d.active));
                        if is_active {
                            let bounds = sidebar_scroll_for_move.bounds();
                            let top = f32::from(bounds.origin.y);
                            let bottom = top + f32::from(bounds.size.height);
                            let cur = sidebar_scroll_for_move.offset();
                            if y < top + AUTO_SCROLL_EDGE_PX {
                                sidebar_scroll_for_move.set_offset(point(
                                    cur.x,
                                    px((f32::from(cur.y) + AUTO_SCROLL_STEP_PX).min(0.0)),
                                ));
                            } else if y > bottom - AUTO_SCROLL_EDGE_PX {
                                let min_y = -f32::from(sidebar_scroll_for_move.max_offset().y).abs();
                                sidebar_scroll_for_move.set_offset(point(
                                    cur.x,
                                    px((f32::from(cur.y) - AUTO_SCROLL_STEP_PX).max(min_y)),
                                ));
                            }
                        }
                        if updated {
                            cx.notify();
                        }
                    }))
                    .child(GliderHost {
                        list: div()
                            .relative()
                            .w_full()
                            .pt(px(4.))
                            .pb(px(16.))
                            .when(booted && !has_visible, |d| {
                                d.child(
                                    div()
                                        .px(px(12.))
                                        .py(px(20.))
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .child("这里还没有会话"),
                                )
                            })
                            .children(items)
                            .into_any_element(),
                        glider: self.motion.glider.clone(),
                        card_bounds: card_bounds_cell,
                        module_bounds: module_bounds_cell,
                        now,
                        color: self.btn.opacity(0.14),
                        bar_color: self.btn,
                    }),
            )
            // 底部：成员与服务（数字是已连接的成员数）、主题背景。
            .child(
                div()
                    .mx(px(-12.))
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .border_t_1()
                    .border_color(rgba(LINE))
                    .flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("service-link")
                            .flex_1()
                            .h(px(37.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(10.))
                            .rounded(px(12.))
                            .text_size(px(12.))
                            .when(!booted, |d| d.opacity(0.45))
                            .when(booted, |d| d.cursor_pointer())
                            .when(self.screen == Screen::Services, |d| {
                                d.bg(self.btn.opacity(0.14)).font_weight(FontWeight::MEDIUM)
                            })
                            .when(booted && self.screen != Screen::Services, |d| {
                                d.hover(|d| d.bg(rgba(0xffffff8c)))
                            })
                            .tooltip(ui::hover_tip("配置本机成员与后台服务"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.booted {
                                    this.enter_services(window, cx);
                                }
                            }))
                            .child(icon("settings", 19., rgba(INK)))
                            .child("成员与服务")
                            .child(
                                div()
                                    .ml_auto()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(5.))
                                    .bg(rgba(0xffffff99))
                                    .text_size(px(10.))
                                    .line_height(px(15.))
                                    .text_color(rgb(0x7f8996))
                                    .child(connected.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id("theme-link")
                            .size(px(38.))
                            .rounded(px(12.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!booted, |d| d.opacity(0.45))
                            .when(booted, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffff8c))))
                            .tooltip(ui::hover_tip("更换主题与背景"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.booted {
                                    this.open_theme_modal(cx);
                                }
                            }))
                            .child(icon("palette", 19., rgb(0x6c6aa8))),
                    ),
            )
            // 「XX 等待回答 · N」（#question-notice）：main.ts:1948 把它 append 在 .sidebar 末尾，所以位置在「成员与服务」这一行下面。
            // 样式照 theme.css:1122（html:not([data-hud]) .question-notice）：无边框、12px 圆角、12px 字、--ink-2 字色、
            // --btn 14% + 白 45% 的淡紫底；padding/margin 取 styles.css:442 的 11px 16px / 8px 16px（侧栏自身还有 12px 内边距）。
            .when(!self.pending_questions.is_empty(), |d| {
                let first = self.pending_questions[0].clone();
                let count = self.pending_questions.len();
                let who = self.member_name(&first.agent_id);
                let label = format!("{who} 等待回答 · {count}");
                let gid = first.group_id.clone();
                let agent = first.agent_id.clone();
                let cid = first.conversation_id.clone();
                d.child(
                    div()
                        .id("question-notice")
                        .mx(px(16.))
                        .my(px(8.))
                        .px(px(16.))
                        .py(px(11.))
                        .rounded(px(12.))
                        .bg(notice_bg)
                        .text_size(px(12.))
                        .text_color(rgb(0x4b5373))
                        .cursor_pointer()
                        .tooltip(ui::hover_tip("跳转到等待回答的会话"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(g) = gid.clone() {
                                this.select_module(g, agent.clone(), window, cx);
                            } else {
                                this.select_conversation(cid.clone(), window, cx);
                            }
                        }))
                        .child(label),
                )
            })
    }

    fn finish_drag_reorder(
        &mut self,
        visible_ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let finished = SIDEBAR_DRAG.with(|s| {
            let mut b = s.borrow_mut();
            let Some(d) = b.take() else {
                return None;
            };
            if d.active {
                // 保留一次点击抑制，防止释放鼠标触发同一行的 on_click 打开会话。
                *b = Some(DragReorderState {
                    suppress_next_click: true,
                    ..Default::default()
                });
                Some(d)
            } else {
                None
            }
        });
        let Some(drag) = finished else {
            return;
        };
        let Some(to_id) = drag.hover_id else {
            cx.notify();
            return;
        };
        let prev_convs = self.conversations.clone();
        let all_ids: Vec<String> = prev_convs.iter().map(|c| c.id.clone()).collect();
        let Some(new_order) =
            compute_reordered_ids(&all_ids, visible_ids, &drag.from_id, &to_id, drag.after)
        else {
            cx.notify();
            return;
        };
        // 乐观重排，失败再回滚。
        let by_id: std::collections::HashMap<String, Conversation> =
            prev_convs.iter().cloned().map(|c| (c.id.clone(), c)).collect();
        self.conversations = new_order
            .iter()
            .filter_map(|id| by_id.get(id).cloned())
            .collect();
        cx.notify();

        let task = invoke::<()>(cx, "set_conversation_order", json!({ "ids": new_order }));
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.conversations = prev_convs;
                    this.toast(e, true, cx);
                });
            }
        })
        .detach();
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

    /// 启动侧栏会话就地改名（main.ts startInlineRename，G-034）。
    pub fn start_inline_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conv) = self.conversations.iter().find(|c| c.id == id).cloned() else { return };
        let original = conv.title.clone();
        let inp = cx.new(|cx| {
            let state = InputState::new(window, cx)
                .placeholder("会话名称")
                .default_value(original.clone());
            state.focus(window, cx);
            state
        });
        window.on_next_frame(|window, cx| {
            window.dispatch_action(Box::new(SelectAll), cx);
        });
        let cid = id.clone();
        let inp_for_limit = inp.clone();
        let sub = cx.subscribe_in(&inp, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let val = inp_for_limit.read(cx).value().to_string();
                if val.chars().count() > RENAME_MAX_CHARS {
                    let capped: String = val.chars().take(RENAME_MAX_CHARS).collect();
                    inp_for_limit.update(cx, |s, cx| s.set_value(capped, window, cx));
                }
            }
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
        let next: String = inp
            .read(cx)
            .value()
            .trim()
            .chars()
            .take(RENAME_MAX_CHARS)
            .collect();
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

    fn conversation_row(
        &mut self,
        i: usize,
        drag: &Option<DragReorderState>,
        card_bounds_cell: &BoundsCell,
        module_bounds_cell: &BoundsCell,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.conversations[i].clone();
        let id = c.id.clone();
        let direct = c.kind == "direct";
        let rooms = self.rooms_by_group.get(&id).cloned().unwrap_or_default();
        let expanded = self.expanded.as_deref() == Some(&id) && !rooms.is_empty();
        let active = self.screen == Screen::Chat && self.selected.as_deref() == Some(&id);
        let gliding_card = self.motion.is_gliding(motion::LEVEL_CARD);
        let inquiries = self.open_inquiries.get(&id).copied().unwrap_or(0);
        let conv_pending = self.pending_questions.iter().any(|q| {
            q.conversation_id == id || q.group_id.as_deref() == Some(id.as_str())
        });
        let avatar = if let Some(f) = self.conversation_face(&id) {
            ui::face(&f, 35., 11., 0.)
        } else if direct {
            c.members
                .first()
                .map(|m| {
                    let f = self.agent_face(m);
                    let badge = self.seat_number(m);
                    ui::face_with_badge(&f, 35., 11., 1.5, badge.as_deref(), self.btn)
                })
                .unwrap_or_else(|| div().into_any_element())
        } else if c.members.len() >= 2 {
            // 没自定头像的群：前两位成员的头像叠在一起（ui::paired_group_face_with_badges，G-031/R2-2）。
            let (m0, m1) = (&c.members[0], &c.members[1]);
            let (a, b) = (self.agent_face(m0), self.agent_face(m1));
            let (badge_a, badge_b) = (self.seat_number(m0), self.seat_number(m1));
            ui::paired_group_face_with_badges(&a, &b, 35., badge_a.as_deref(), badge_b.as_deref(), self.btn)
        } else {
            div()
                .size(px(35.))
                .flex_none()
                .rounded(px(11.))
                .bg(rgba(0xffffffb3))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("group", 18., rgb(0x636c79)))
                .into_any_element()
        };
        // 预览：去掉附件块与提问块（G-036）；没有正文时显示成员副标题 / 「N 位成员 · 新的讨论」。
        let preview = {
            let (body, atts) = data::strip_attachments(&c.preview);
            let clean = chat::strip_question_blocks(&body, false)
                .replace('\n', " ")
                .trim()
                .to_string();
            if !clean.is_empty() {
                clean
            } else if !atts.is_empty() {
                "[附件]".into()
            } else if direct {
                c.members
                    .first()
                    .and_then(|m| self.agents.iter().find(|a| &a.id == m))
                    .map(|a| a.subtitle.clone())
                    .unwrap_or_default()
            } else {
                format!("{} 位成员 · 新的讨论", c.members.len())
            }
        };
        let time = (c.message_count > 0).then(|| data::hm(c.updated_at));
        let renaming_inp = self
            .renaming_conv
            .as_ref()
            .filter(|(rid, _, _, _)| rid == &id)
            .map(|(_, inp, _, _)| inp.clone());
        let is_renaming = renaming_inp.is_some();
        let is_dragging_self = drag.as_ref().is_some_and(|d| d.active && d.from_id == id);
        let drop_indicator = drag.as_ref().and_then(|d| {
            if d.active && d.from_id != id && d.hover_id.as_deref() == Some(id.as_str()) {
                Some(d.after)
            } else {
                None
            }
        });
        let row_group = SharedString::from(format!("conv-row-{i}"));
        let row_top_est = i as f32 * (ROW_H + 1.0);
        let id_ctx = id.clone();
        let id_down = id.clone();
        let id_move = id.clone();
        let id_expand = id.clone();

        let row = div()
            .id(("conv", i))
            .group(row_group.clone())
            .relative()
            .h(px(ROW_H))
            .mb(px(1.))
            .flex()
            .items_center()
            .gap(px(9.))
            .pl(px(9.))
            .pr(px(if active { 10. } else { 9. }))
            .rounded(px(12.))
            .cursor_pointer()
            .when(is_dragging_self, |d| d.opacity(0.45))
            .when(active, |d| {
                let d = d.when(!gliding_card, |d| {
                    d.bg(self.btn.opacity(0.14)).child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(13.))
                            .w(px(3.))
                            .h(px(34.))
                            .rounded(px(3.))
                            .bg(self.btn),
                    )
                });
                capture_bounds(d, card_bounds_cell.clone())
            })
            .when(!active, |d| {
                d.hover(|d| d.bg(rgba(0xffffff66)).left(px(2.)))
            })
            .when_some(drop_indicator, |d, after| {
                d.child(
                    div()
                        .absolute()
                        .left(px(6.))
                        .right(px(6.))
                        .when(!after, |d| d.top_0())
                        .when(after, |d| d.bottom_0())
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(self.btn),
                )
            })
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, _| {
                if is_renaming {
                    return;
                }
                SIDEBAR_DRAG.with(|s| {
                    *s.borrow_mut() = Some(DragReorderState {
                        from_id: id_down.clone(),
                        start_y: ev.position.y.into(),
                        active: false,
                        hover_id: None,
                        after: false,
                        suppress_next_click: false,
                    });
                });
            })
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let py: f32 = ev.position.y.into();
                let list_top = f32::from(this.sidebar_scroll.bounds().origin.y);
                let scroll_y = f32::from(this.sidebar_scroll.offset().y);
                let local_y = py - list_top - scroll_y - 4.0 - row_top_est;
                let after = local_y >= ROW_H * 0.5;
                let changed = SIDEBAR_DRAG.with(|s| {
                    let mut b = s.borrow_mut();
                    let Some(d) = b.as_mut() else {
                        return false;
                    };
                    if !d.active && (py - d.start_y).abs() > DRAG_THRESHOLD_PX {
                        d.active = true;
                        d.suppress_next_click = true;
                    }
                    if d.active && (d.hover_id.as_deref() != Some(id_move.as_str()) || d.after != after)
                    {
                        d.hover_id = Some(id_move.clone());
                        d.after = after;
                        return true;
                    }
                    false
                });
                if changed {
                    cx.notify();
                }
            }))
            .on_click({
                let id = id.clone();
                cx.listener(move |this, _, window, cx| {
                    let suppressed = SIDEBAR_DRAG.with(|s| {
                        let mut b = s.borrow_mut();
                        if let Some(d) = b.as_mut() {
                            if d.suppress_next_click {
                                *b = None;
                                return true;
                            }
                        }
                        *b = None;
                        false
                    });
                    if suppressed {
                        return;
                    }
                    this.select_conversation(id.clone(), window, cx);
                })
            })
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.open_conversation_context_menu(id_ctx.clone(), ev.position, cx);
            }))
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(match renaming_inp {
                        Some(inp) => div()
                            .id("conv-inline-rename")
                            .h(px(22.))
                            .px(px(6.))
                            .rounded(px(5.))
                            .bg(rgba(0xffffffd9))
                            .border_1()
                            .border_color(self.btn)
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                if ev.keystroke.key.as_str().eq_ignore_ascii_case("escape") {
                                    this.renaming_conv = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .child(Input::new(&inp).appearance(false).text_size(px(12.5)))
                            .into_any_element(),
                        None => div()
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(INK))
                            .truncate()
                            .child(c.title.clone())
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(rgb(0x8b90a8))
                            .truncate()
                            .child(preview),
                    ),
            )
            // 右侧：待回答角标 / N 问角标 / 最后一条时间（折叠项目悬停整行时整块淡出让位给 .project-expand，G-033）。
            .when(!expanded, |d| {
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(rgb(0x98a0ab))
                        .when(!rooms.is_empty(), |d| {
                            d.group_hover(row_group.clone(), |d| d.opacity(0.))
                        })
                        .when(conv_pending, |d| {
                            d.child(
                                div()
                                    .id(("conv-pending", i))
                                    .px(px(6.))
                                    .rounded_full()
                                    .bg(rgba(0xb5873a29))
                                    .text_size(px(11.))
                                    .line_height(px(17.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xa37121))
                                    .tooltip(ui::hover_tip("有成员在等待你的回答"))
                                    .child("待回答"),
                            )
                        })
                        .when(!conv_pending && inquiries > 0, |d| {
                            d.child(
                                div()
                                    .id(("conv-inq", i))
                                    .px(px(6.))
                                    .rounded_full()
                                    .bg(rgba(0xb5873a21))
                                    .text_size(px(11.))
                                    .line_height(px(17.))
                                    .text_color(rgb(0xb5873a))
                                    .tooltip(ui::hover_tip(format!("{inquiries} 个问题待你确认")))
                                    .child(format!("{inquiries} 问")),
                            )
                        })
                        .child(match time {
                            Some(t) => div().child(t),
                            None => div().size(px(4.)).rounded_full().bg(rgb(0xb4b9c1)),
                        }),
                )
            })
            // 项目群右侧展开钮：.project-expand（styles.css:102-104 + theme.css:667-671）。
            // 24×24 圆、14px 箭头（16 视图的 M6 3.5→10.5 8→6 12.5，描边 1.7 缩到 14px 合 1.5px）；
            // 收起态平时不占地方、悬停整行才浮出；悬停是白 90% 圆底 + 淡紫 1px 内描边 + 2px/8px 投影；展开态淡紫 14% 圆底、箭头转 90°。
            .when(!rooms.is_empty(), |d| {
                d.child(
                    div()
                        .id(("expand", i))
                        .absolute()
                        .right(px(7.))
                        .top(px(18.))
                        .size(px(24.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tooltip(ui::hover_tip(if expanded {
                            "收起项目子栏"
                        } else {
                            "展开项目子栏"
                        }))
                        .when(expanded, |d| {
                            d.bg(rgba(0xa598d824)).child(chevron_icon(14., true, rgba(ACCENT2)))
                        })
                        .when(!expanded, |d| {
                            d.opacity(0.)
                                .group_hover(row_group, |d| d.opacity(1.))
                                .hover(|d| {
                                    d.bg(rgba(0xffffffe6))
                                        .border_1()
                                        .border_color(rgba(0xa598d847))
                                        .shadow(vec![BoxShadow {
                                            color: rgba(0x6260a829).into(),
                                            offset: point(px(0.), px(2.)),
                                            blur_radius: crate::ui::css_blur(8.),
                                            spread_radius: px(0.),
                                            inset: false,
                                        }])
                                })
                                .child(chevron_icon(14., false, rgba(ACCENT2)))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.expanded.as_deref() == Some(&id_expand) {
                                this.expanded = None;
                            } else {
                                this.expanded = Some(id_expand.clone());
                                this.motion.open_fold(&format!("fold-{id_expand}"));
                            }
                            cx.notify();
                        })),
                )
            });

        if !expanded {
            return div().child(row).into_any_element();
        }
        let leader = self.leader.clone();
        let live_jobs = self.live_brain_jobs.get(&id).copied().unwrap_or(0);
        let (current, btn) = (self.module.clone(), self.btn);
        let gliding_mod = self.motion.is_gliding(motion::LEVEL_MODULE);
        let module_on = |m: &str| active && current.as_deref() == Some(m);
        let module = |key: &'static str,
                      glyph: &'static str,
                      label: String,
                      on: bool,
                      tip: Option<String>,
                      badge: Option<Div>,
                      cx: &mut Context<Self>| {
            let group = id.clone();
            div()
                .id(SharedString::from(format!("{key}-{group}")))
                .h(px(32.))
                .flex()
                .items_center()
                .gap(px(7.))
                .px(px(7.))
                .rounded(px(8.))
                .text_size(px(12.))
                .cursor_pointer()
                .when(on, |d| {
                    let d = d
                        .when(!gliding_mod, |d| d.bg(btn.opacity(0.14)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(INK))
                        .relative();
                    capture_bounds(d, module_bounds_cell.clone())
                })
                .when(!on, |d| d.text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffff73))))
                .when_some(tip, |d, t| d.tooltip(ui::hover_tip(t)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_module(group.clone(), key.to_string(), window, cx)
                }))
                .child(
                    div()
                        .size(px(19.))
                        .rounded(px(6.))
                        .bg(rgba(0xffffff99))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(rgba(ACCENT2))
                        .child(glyph),
                )
                .child(label)
                .children(badge)
        };
        let inq_badge = (inquiries > 0).then(|| {
            div()
                .ml_auto()
                .px(px(6.))
                .rounded_full()
                .bg(rgba(0xb5873a21))
                .text_size(px(11.))
                .line_height(px(17.))
                .text_color(rgb(0xb5873a))
                .child(inquiries.to_string())
        });
        let jobs_badge = (live_jobs > 0).then(|| {
            div()
                .ml_auto()
                .text_size(px(11.))
                .text_color(rgb(0x4a9f7b))
                .child(format!("{live_jobs} 进行中"))
        });
        let mut kids: Vec<AnyElement> = vec![
            module("team", "☷", "团队对话".into(), module_on("team"), None, None, cx)
                .into_any_element(),
            module(
                "inquiries",
                "?",
                "协作问答".into(),
                module_on("inquiries"),
                (inquiries > 0).then(|| format!("协作问答里有 {inquiries} 个问题待你确认")),
                inq_badge,
                cx,
            )
            .into_any_element(),
            module(
                "brain-jobs",
                "⇄",
                format!("{}任务", inquiries::ld(&leader, false, true)),
                module_on("brain-jobs"),
                (live_jobs > 0).then(|| format!("{live_jobs} 项任务进行中")),
                jobs_badge,
                cx,
            )
            .into_any_element(),
        ];
        for (r, chat) in rooms.iter().enumerate() {
            let on = module_on(&chat.agent_id);
            let f = self.agent_face(&chat.agent_id);
            let seat = self.seat_number(&chat.agent_id);
            let agent_pending = self.pending_questions.iter().any(|q| {
                q.group_id.as_deref() == Some(id.as_str()) && q.agent_id == chat.agent_id
            });
            let busy = data::busy_in(
                self.runtimes.get(crate::snapshot::base_agent(&chat.agent_id)),
                &chat.conversation_id,
            );
            let pulse = self.motion.pulse_01(motion::PULSE_MEMBER_MS);
            let name = if chat.name.is_empty() {
                self.global_name(&chat.agent_id)
            } else {
                chat.name.clone()
            };
            let (group, agent) = (id.clone(), chat.agent_id.clone());
            kids.push(
                div()
                    .id(("room", i * 100 + r))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(7.))
                    .rounded(px(8.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(on, |d| {
                        let d = d
                            .when(!gliding_mod, |d| d.bg(self.btn.opacity(0.14)))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba(INK))
                            .relative();
                        capture_bounds(d, module_bounds_cell.clone())
                    })
                    .when(!on, |d| d.text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffff73))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_module(group.clone(), agent.clone(), window, cx)
                    }))
                    .child(ui::face_with_badge(&f, 19., 6., 1.5, seat.as_deref(), self.btn))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(agent_pending, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .px(px(5.))
                                .rounded_full()
                                .bg(rgba(0xb5873a29))
                                .text_size(px(10.5))
                                .line_height(px(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(0xa37121))
                                .child("待答"),
                        )
                    })
                    .when(!agent_pending && busy, |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .mr(px(3.))
                                .size(px(12.))
                                .rounded_full()
                                .bg(rgba(0xa598d840))
                                .opacity(0.6 + 0.4 * pulse)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().size(px(6.)).rounded_full().bg(self.btn)),
                        )
                    })
                    .into_any_element(),
            );
        }
        let fold_key = format!("fold-{id}");
        let subnav = div()
            .relative()
            .mt(px(3.))
            .mb(px(4.))
            .ml(px(32.))
            .pl(px(9.))
            .border_l_1()
            .border_color(rgba(0xa598d859))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(kids);
        div()
            .mb(px(5.))
            .child(row)
            .child(self.motion.apply_fold_in(&fold_key, subnav))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::compute_reordered_ids;

    /// #question-notice 的底色是「--btn 14% + 白 45%」的淡紫；mix_btn_white 收比例不收百分数，
    /// 传 14.0 会被 clamp 成 100%（实心紫底），v4 审图 01 就是这个。这里把调用参数钉住。
    #[test]
    fn question_notice_bg_is_translucent_lavender() {
        let btn: gpui_kit::Hsla = gpui_kit::rgba(0x8b80c4ff).into();
        let mix = |pct: f32| -> gpui_kit::Rgba { crate::inquiries::mix_btn_white(btn, pct, 0.45).into() };
        let bg = mix(0.14);
        assert!((bg.a - 0.527).abs() < 0.01, "alpha {}", bg.a);
        assert!(bg.r > 0.8, "r {}", bg.r);
    }

    fn vecs(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn drag_reorder_moves_before_after_and_respects_filtered_slots() {
        let all = vecs(&["a", "b", "c", "d"]);
        // 向下拖到 c 之后：[b, c, a, d]
        assert_eq!(
            compute_reordered_ids(&all, &all, "a", "c", true),
            Some(vecs(&["b", "c", "a", "d"]))
        );
        // 向上拖到 b 之前：[a, d, b, c]
        assert_eq!(
            compute_reordered_ids(&all, &all, "d", "b", false),
            Some(vecs(&["a", "d", "b", "c"]))
        );
        // 仅在过滤子集 ["b", "d"] 中把 d 移到 b 之前，隐藏项 "a"/"c" 槽位保持不动：[d, b] -> ["a", "d", "c", "b"]
        let vis = vecs(&["b", "d"]);
        assert_eq!(
            compute_reordered_ids(&all, &vis, "d", "b", false),
            Some(vecs(&["a", "d", "c", "b"]))
        );
        // 同位置不动应返回 None
        assert_eq!(compute_reordered_ids(&all, &all, "a", "b", false), None);
        assert_eq!(compute_reordered_ids(&all, &all, "b", "b", true), None);
    }
}
