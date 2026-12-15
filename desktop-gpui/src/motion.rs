//! 动效引擎：对齐 src/motion.ts 与 src/theme.css 的动效（换页化雾、侧栏两层滑块、子栏展开、新消息浮现、弹窗/抽屉/吐司入场、
//! 呼吸点与计划图流光、高亮闪烁）。
//!
//! 设计：每个动效都是「起点时间 + 时长」的纯状态机，`frame(now)` 算出当前帧的数值；`MotionController` 聚合全部状态机，
//! 只有存在没播完的过渡时才 `request_animation_frame()` 满帧；界面里只剩「活着的」呼吸/流光时由视图按 30 帧补帧
//! （`Hub::pulse_frame`），静止时一帧都不请求（0% CPU）。
//! 所有状态机的时间都由调用方传入（`Instant`），测试不需要睡眠。
//!
//! 接入方式（#36）：
//! 1. 视图持有 `motion: MotionController`；`render` 开头 `self.motion.sync(Instant::now())`，结尾 `motion.advance(now)` 为真就 `request_animation_frame()`；
//! 2. 切页/切会话时 `motion.view.trigger(key, now)`；根内容用 `apply_view_enter(el)`，再叠 `view_veil(底色)`；
//! 3. 侧栏每次布局后用 `glider.set_target(level, y, h, now)` 报告选中项位置（**列表内容坐标**，不含滚动偏移），
//!    `is_gliding(level)` 为真时把卡片自己的底色藏起来，改画 `render_glider(...)`；
//! 4. 聊天每次渲染前 `arrivals.observe(会话 key, 消息 id 们, now)`，消息行用 `apply_arrive(id, el)`；
//! 5. 弹窗 / 抽屉 / 吐司：`apply_modal_in(key, el)` 等，关闭时 `close_overlay(key)`；
//! 6. 呼吸点用 `pulse_01(period)`，计划图 `doing` 边用 `dash_offset(...)`，闪烁用 `flash(key)` + `flash_alpha(key)`。
//!
//! 不跟随系统的「减少动态效果」（与 motion.ts 一致）。
#![allow(dead_code)] // F-1~F-5 将陆续接入 glider / arrivals / folds / overlays / flash 等方法

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    f32::consts::TAU,
    rc::Rc,
    time::Instant,
};

use gpui_kit::{
    div, px, relative, AnyElement, App, Bounds, ContentMask, Display, Div, Element, ElementId,
    FlexDirection, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Overflow,
    ParentElement, Pixels, Point, Style, Styled, Window,
};

// ---------------------------------------------------------------------------------------------------------------------
// 数学核心
// ---------------------------------------------------------------------------------------------------------------------

pub fn clamp01(t: f32) -> f32 { t.clamp(0.0, 1.0) }

pub fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

/// 对称的 ease-in-out（平滑阶梯）。
pub fn ease_in_out(t: f32) -> f32 {
    let t = clamp01(t);
    t * t * (3.0 - 2.0 * t)
}

/// 解 `cubic-bezier(x1, y1, x2, y2)`：先用牛顿迭代按 x 反求参数，不收敛时退回二分。
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = clamp01(x);
    if x == 0.0 || x == 1.0 { return x; }
    let at = |a: f32, b: f32, s: f32| 3.0 * a * (1.0 - s) * (1.0 - s) * s + 3.0 * b * (1.0 - s) * s * s + s * s * s;
    let slope = |a: f32, b: f32, s: f32| 3.0 * a * (1.0 - s) * (1.0 - s) + 6.0 * (b - a) * (1.0 - s) * s + 3.0 * (1.0 - b) * s * s;
    let mut s = x;
    for _ in 0..8 {
        let err = at(x1, x2, s) - x;
        if err.abs() < 1e-6 { return at(y1, y2, s); }
        let d = slope(x1, x2, s);
        if d.abs() < 1e-6 { break; }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    s = x;
    for _ in 0..32 {
        let v = at(x1, x2, s);
        if (v - x).abs() < 1e-6 { break; }
        if v < x { lo = s } else { hi = s }
        s = (lo + hi) / 2.0;
    }
    at(y1, y2, s)
}

/// theme.css 的 `--ease: cubic-bezier(.2, .8, .2, 1)`。
pub fn ease_tongxi(t: f32) -> f32 { cubic_bezier(0.2, 0.8, 0.2, 1.0, t) }

/// 起点 + 时长：`raw` 给出 0..1 的线性进度，没起步或已播完都是 `None`。
#[derive(Clone, Copy, Default)]
struct Timed { started: Option<Instant>, ms: f32 }

impl Timed {
    fn start(&mut self, now: Instant, ms: f32) { *self = Self { started: Some(now), ms }; }
    fn raw(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.started?).as_secs_f32() * 1000.0 / self.ms;
        (t < 1.0).then_some(t)
    }
    fn active(&self, now: Instant) -> bool { self.raw(now).is_some() }
    /// 播完（或没起步）按 1 算：入场动效静止时就是终态。
    fn eased(&self, now: Instant) -> f32 { self.raw(now).map_or(1.0, ease_tongxi) }
}

// ---------------------------------------------------------------------------------------------------------------------
// 换页：旧页面化雾淡出 + 新页面清晰上浮
// ---------------------------------------------------------------------------------------------------------------------

pub const VIEW_ENTER_MS: f32 = 420.0; // theme.css fog-in 是 .46s；任务要求 300–420ms，取上限
pub const VIEW_FOG_MS: f32 = 300.0; // fog-out .3s
pub const VIEW_ENTER_DY: f32 = 8.0;
/// 雾层起始的最大不透明度：GPUI 留不住旧页面，只能盖一层同底色的薄雾再淡掉，别盖死。
pub const VIEW_VEIL_MAX: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewFrame {
    pub opacity: f32,
    pub offset_y: f32,
    pub fog_veil_alpha: f32,
}

impl ViewFrame {
    pub const REST: Self = Self { opacity: 1.0, offset_y: 0.0, fog_veil_alpha: 0.0 };
    pub fn at_rest(&self) -> bool { *self == Self::REST }
}

#[derive(Default)]
pub struct ViewTransition { key: Option<String>, enter: Timed, fog: Timed }

impl ViewTransition {
    /// 切到 `key`：变了才播（第一次进来只记 key，不播）。返回是否起了动效。
    pub fn trigger(&mut self, key: &str, now: Instant) -> bool {
        let changed = self.key.as_deref().is_some_and(|old| old != key);
        if self.key.as_deref() != Some(key) { self.key = Some(key.to_owned()); }
        if changed { self.force(now); }
        changed
    }

    /// 不看 key，直接播一次（同一页重新载入等）。
    pub fn force(&mut self, now: Instant) {
        self.enter.start(now, VIEW_ENTER_MS);
        self.fog.start(now, VIEW_FOG_MS);
    }

    pub fn animating(&self, now: Instant) -> bool { self.enter.active(now) || self.fog.active(now) }

    pub fn frame(&self, now: Instant) -> ViewFrame {
        let e = self.enter.eased(now);
        let veil = self.fog.raw(now).map_or(0.0, |t| VIEW_VEIL_MAX * (1.0 - ease_tongxi(t)));
        ViewFrame { opacity: e, offset_y: lerp(VIEW_ENTER_DY, 0.0, e), fog_veil_alpha: veil }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 侧栏两层选中滑块
// ---------------------------------------------------------------------------------------------------------------------

pub const LEVEL_CARD: usize = 0; // .conversation.active
pub const LEVEL_MODULE: usize = 1; // .project-module-row.active

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GliderRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Default, Clone)]
struct GliderLevel {
    key: Option<String>,
    est_target: Option<GliderRect>,
    target: Option<GliderRect>,
    from: Option<GliderRect>,
    started: Option<Instant>,
    duration: f32,
    measured: bool,
}

impl GliderLevel {
    fn rect(&self, now: Instant) -> Option<GliderRect> {
        let to = self.target?;
        let (Some(from), Some(started)) = (self.from, self.started) else { return Some(to) };
        let t = now.saturating_duration_since(started).as_secs_f32() * 1000.0 / self.duration;
        if t >= 1.0 { return Some(to) }
        let e = ease_tongxi(t);
        Some(GliderRect {
            x: lerp(from.x, to.x, e),
            y: lerp(from.y, to.y, e),
            w: lerp(from.w, to.w, e),
            h: lerp(from.h, to.h, e),
        })
    }
    fn gliding(&self, now: Instant) -> bool {
        self.started.is_some_and(|s| (now.saturating_duration_since(s).as_secs_f32() * 1000.0) < self.duration && self.from.is_some())
    }
}

#[derive(Default, Clone)]
pub struct SidebarGlider {
    levels: Rc<RefCell<[GliderLevel; 2]>>,
}

/// motion.ts：`min(460, 260 + |dy| / 4)` ms。
pub fn glide_duration_ms(from_y: f32, to_y: f32) -> f32 { (260.0 + (to_y - from_y).abs() / 4.0).min(460.0) }

fn moved_pos(a: GliderRect, b: GliderRect) -> bool {
    (a.x - b.x).abs() >= 1.0 || (a.y - b.y).abs() >= 1.0 || (a.h - b.h).abs() >= 1.0
}

impl SidebarGlider {
    /// 报告某层选中项现在的位置（列表内容坐标）。位置没变就什么都不做；变了就从「此刻看上去的位置」接着滑，
    /// 所以半路换目标不会跳。该层原本没有选中项（收起的子栏、刚进来）时直接落位不滑，免得从侧栏外面飞进来。
    pub fn set_target(&mut self, level: usize, to: GliderRect, now: Instant) {
        let mut levels = self.levels.borrow_mut();
        let lv = &mut levels[level];
        if let Some(t) = lv.target.filter(|t| !moved_pos(*t, to)) {
            if !lv.gliding(now) && (t.w - to.w).abs() >= 1.0 {
                lv.target = Some(GliderRect { w: to.w, ..t });
            }
            return;
        }
        let from = lv.rect(now);
        lv.target = Some(to);
        lv.est_target = Some(to);
        lv.from = None;
        lv.started = None;
        lv.measured = true;
        if let Some(from) = from.filter(|f| moved_pos(*f, to)) {
            lv.from = Some(from);
            lv.started = Some(now);
            lv.duration = glide_duration_ms(from.y, to.y);
        }
    }

    /// 渲染阶段登记某层选中项的标识与估算位置：
    /// 切换瞬间立刻进入滑行状态（好让当前帧就把卡片底色藏起来、并在帧末请求下一帧），实际坐标在 prepaint 量到后再精确收口。
    pub fn begin_target(&self, level: usize, key: &str, est: GliderRect, now: Instant) {
        let mut levels = self.levels.borrow_mut();
        let lv = &mut levels[level];
        let key_changed = lv.key.as_deref() != Some(key);
        let est_moved = lv.est_target.is_some_and(|e| moved_pos(e, est));
        if !key_changed && !est_moved {
            return;
        }
        let from = lv.rect(now);
        lv.key = Some(key.to_owned());
        lv.est_target = Some(est);
        lv.target = Some(est);
        lv.from = None;
        lv.started = None;
        lv.measured = false;
        if let Some(from) = from.filter(|f| moved_pos(*f, est)) {
            lv.from = Some(from);
            lv.started = Some(now);
            lv.duration = glide_duration_ms(from.y, est.y);
        }
    }

    /// prepaint 量到列表内容坐标里的真实 `Bounds` 后更新终点，避免 DPI 取整造成的像素漂移。
    pub fn commit_measured_target(&self, level: usize, exact: GliderRect, now: Instant) {
        let mut levels = self.levels.borrow_mut();
        let lv = &mut levels[level];
        if lv.target.is_none() {
            return;
        }
        if lv.gliding(now) {
            lv.target = Some(exact);
            lv.measured = true;
            if let Some(from) = lv.from {
                if !moved_pos(from, exact) {
                    lv.from = None;
                    lv.started = None;
                } else {
                    lv.duration = glide_duration_ms(from.y, exact.y);
                }
            }
        } else {
            lv.target = Some(exact);
            lv.from = None;
            lv.started = None;
            lv.measured = true;
        }
    }

    /// 该层没有选中项了。
    pub fn clear_target(&self, level: usize) { self.levels.borrow_mut()[level] = GliderLevel::default(); }

    /// 此刻滑块应该画在哪；没有选中项时 `None`。
    pub fn rect(&self, level: usize, now: Instant) -> Option<GliderRect> { self.levels.borrow()[level].rect(now) }

    /// 正在滑：此时卡片自己的底色要藏起来，由滑块代画。
    pub fn is_gliding(&self, level: usize, now: Instant) -> bool { self.levels.borrow()[level].gliding(now) }

    pub fn animating(&self, now: Instant) -> bool { self.levels.borrow().iter().any(|l| l.gliding(now)) }
}

// ---------------------------------------------------------------------------------------------------------------------
// 项目子栏展开
// ---------------------------------------------------------------------------------------------------------------------

pub const FOLD_MS: f32 = 240.0;
pub const FOLD_DY: f32 = -4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoldFrame { pub opacity: f32, pub offset_y: f32 }

#[derive(Default)]
pub struct FoldTransition { t: Timed }

impl FoldTransition {
    pub fn open(&mut self, now: Instant) { self.t.start(now, FOLD_MS); }
    pub fn animating(&self, now: Instant) -> bool { self.t.active(now) }
    pub fn frame(&self, now: Instant) -> FoldFrame {
        let e = self.t.eased(now);
        FoldFrame { opacity: e, offset_y: lerp(FOLD_DY, 0.0, e) }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 思考 / 工具块展开收起（对齐 src/theme.css details::details-content 的 300ms 高度过渡 + overflow: clip）
// ---------------------------------------------------------------------------------------------------------------------

pub const DISCLOSURE_MS: f32 = 220.0;

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - clamp01(t);
    1.0 - inv * inv * inv
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DisclosureState {
    Closed,
    Open,
    Animating { progress: f32, opening: bool },
}

#[derive(Clone)]
struct DisclosureAnim {
    opening: bool,
    from: f32,
    t: Timed,
    row_ix: Option<usize>,
    view_key: Option<String>,
}

impl DisclosureAnim {
    fn progress(&self, now: Instant) -> f32 {
        let to = if self.opening { 1.0 } else { 0.0 };
        let e = self.t.raw(now).map_or(1.0, ease_out_cubic);
        lerp(self.from, to, e)
    }
}

#[derive(Default)]
struct DisclosureInner {
    anims: HashMap<String, DisclosureAnim>,
    heights: HashMap<String, f32>,
}

/// 聊天气泡 / 成员会话里思考与工具块的展开/收起状态机。
///
/// 内部使用 `Rc<RefCell<...>>`，克隆为 O(1) 指针拷贝，可在 `MessageScroller` 行渲染闭包中直接读取状态，
/// 并在 `DisclosureClip::prepaint` 中回写实测自然高度，支持展开、收起及中途反向。
#[derive(Clone, Default)]
pub struct DisclosureTracker {
    inner: Rc<RefCell<DisclosureInner>>,
}

impl DisclosureTracker {
    /// 用户点击展开或收起某块（虚拟列表里的消息行）：若正在反向播，从当前进度接着走，不跳。
    pub fn toggle(&self, key: &str, open_now: bool, row_ix: usize, view_key: String, now: Instant) {
        self.toggle_inner(key, open_now, Some(row_ix), Some(view_key), now);
    }

    /// 非虚拟列表容器（如侧栏协作会话子栏）的展开/收起动画：不触发聊天列表 remeasure，但同样 300ms 高度裁剪过渡。
    pub fn toggle_static(&self, key: &str, open_now: bool, now: Instant) {
        self.toggle_inner(key, open_now, None, None, now);
    }

    fn toggle_inner(&self, key: &str, open_now: bool, row_ix: Option<usize>, view_key: Option<String>, now: Instant) {
        let mut inner = self.inner.borrow_mut();
        let from = inner
            .anims
            .get(key)
            .map(|a| a.progress(now))
            .unwrap_or(if open_now { 0.0 } else { 1.0 });
        let mut t = Timed::default();
        t.start(now, DISCLOSURE_MS);
        inner.anims.insert(
            key.to_owned(),
            DisclosureAnim { opening: open_now, from, t, row_ix, view_key },
        );
    }

    /// 渲染时查询该块的当前展示态：静止展开返回 `Open`（不重播动画），动画中返回 `Animating`，收起返回 `Closed`。
    pub fn state(&self, key: &str, open: bool, now: Instant) -> DisclosureState {
        let inner = self.inner.borrow();
        if let Some(anim) = inner.anims.get(key) {
            if anim.t.active(now) {
                return DisclosureState::Animating {
                    progress: anim.progress(now),
                    opening: anim.opening,
                };
            }
            return if anim.opening { DisclosureState::Open } else { DisclosureState::Closed };
        }
        if open { DisclosureState::Open } else { DisclosureState::Closed }
    }

    pub fn record_height(&self, key: &str, height: f32) {
        if height > 0.5 {
            self.inner.borrow_mut().heights.insert(key.to_owned(), height);
        }
    }

    pub fn measured_height(&self, key: &str) -> Option<f32> {
        self.inner.borrow().heights.get(key).copied()
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.inner.borrow().anims.values().any(|a| a.t.active(now))
    }

    /// 每帧 `Hub::render` 开头调用：返回当前视图里需要 `remeasure_items` 的行号集合（含刚播完需收尾的一帧），
    /// 并清理已播完或属于旧视图的动画记录。
    pub fn take_remeasure_rows(&self, view_key: &str, now: Instant) -> Vec<usize> {
        let mut inner = self.inner.borrow_mut();
        let mut rows: Vec<usize> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        for (k, anim) in inner.anims.iter() {
            if let Some(vk) = anim.view_key.as_deref() {
                if vk != view_key {
                    done.push(k.clone());
                    continue;
                }
            }
            if let Some(ix) = anim.row_ix {
                if !rows.contains(&ix) {
                    rows.push(ix);
                }
            }
            if !anim.t.active(now) {
                done.push(k.clone());
            }
        }
        for k in done {
            inner.anims.remove(&k);
        }
        rows.sort_unstable();
        rows
    }

    /// 把折叠块正文包成可顺滑高度展开/收起的裁剪容器；静止收起时返回 `None`。
    /// Open 态与 Animating 态保持完全相同的外/内层布局树结构，确保动画结束切换时 0px 位移跳变。
    pub fn wrap(&self, key: &str, open: bool, now: Instant, build: impl FnOnce() -> AnyElement) -> Option<AnyElement> {
        match self.state(key, open, now) {
            DisclosureState::Closed => None,
            DisclosureState::Open => Some(
                DisclosureClip {
                    key: key.to_owned(),
                    child: div().w_full().flex_none().child(build()).into_any_element(),
                    tracker: self.clone(),
                    progress: None,
                    opening: false,
                }
                .into_any_element(),
            ),
            DisclosureState::Animating { progress, opening } => {
                let opacity = lerp(0.25, 1.0, progress);
                Some(
                    DisclosureClip {
                        key: key.to_owned(),
                        child: div().w_full().flex_none().opacity(opacity).child(build()).into_any_element(),
                        tracker: self.clone(),
                        progress: Some(progress),
                        opening,
                    }
                    .into_any_element(),
                )
            }
        }
    }
}

/// 折叠内容高度裁剪容器：
/// - 静止展开（`progress == None`）与动画态共用同一层 FlexColumn 外壳，仅切 `height: Auto` vs `px(clip_h)`，
///   消除结束帧元素树切换带来的布局抖动与卡顿位移；
/// - 内部 `flex_none()` 保持自然高度不压扁，动画态用 `with_content_mask` 裁剪并取整像素高度。
pub struct DisclosureClip {
    key: String,
    child: AnyElement,
    tracker: DisclosureTracker,
    progress: Option<f32>,
    opening: bool,
}

impl Element for DisclosureClip {
    type RequestLayoutState = (LayoutId, bool);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, (LayoutId, bool)) {
        let child_id = self.child.request_layout(window, cx);
        let mut style = Style::default();
        style.display = Display::Flex;
        style.flex_direction = FlexDirection::Column;
        style.size.width = relative(1.0).into();

        let clipped = if let Some(p) = self.progress {
            let cached = self.tracker.measured_height(&self.key);
            // 首次收起但还没测过高度时先按 Auto 渲染一帧量出自然高度，避免闪跳到 0。
            if !self.opening && cached.is_none() {
                false
            } else {
                // 展开首帧至少保留 2px 高度，防止列表在高度增量为 0 时误判贴底而重新开启 tail-follow。
                let clip_h = match cached {
                    Some(h) => {
                        let raw = (h * p).round();
                        if self.opening { raw.max(2.0).min(h.round()) } else { raw.max(0.0) }
                    }
                    None => 2.0,
                };
                style.size.height = px(clip_h).into();
                style.overflow = Point { x: Overflow::Visible, y: Overflow::Hidden };
                true
            }
        } else {
            false
        };

        let outer_id = window.request_layout(style, [child_id], cx);
        (outer_id, (child_id, clipped))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (LayoutId, bool),
        window: &mut Window,
        cx: &mut App,
    ) {
        let (cid, clipped) = *state;
        let child_bounds = window.layout_bounds(cid);
        self.tracker.record_height(&self.key, f32::from(child_bounds.size.height));
        if clipped {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                self.child.prepaint(window, cx);
            });
        } else {
            self.child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (LayoutId, bool),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let (_, clipped) = *state;
        if clipped {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                self.child.paint(window, cx);
            });
        } else {
            self.child.paint(window, cx);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 新消息浮现
// ---------------------------------------------------------------------------------------------------------------------

pub const ARRIVE_MS: f32 = 500.0;
pub const ARRIVE_DY: f32 = 14.0;
pub const ARRIVE_SCALE: f32 = 0.97;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArrivalFrame { pub opacity: f32, pub offset_y: f32, pub scale: f32 }

#[derive(Default)]
pub struct ArrivalTracker { view: Option<String>, seen: HashSet<String>, arrived: HashMap<String, Timed> }

impl ArrivalTracker {
    /// 每次渲染前报告当前会话和它现有的消息 id（`(id, 补载的历史)`；补载的只记已见、不播）。
    /// 会话变了：已有的这一批一次性记已见，不播。同一会话里新出现的 id 才记到达时间。
    /// 注意：会话刚切过来、历史还没载完时，后到的历史要标 `backfill = true`，否则会被当成新消息播放。
    pub fn observe_flagged<'a>(&mut self, view: &str, items: impl IntoIterator<Item = (&'a str, bool)>, now: Instant) {
        let fresh = self.view.as_deref() != Some(view);
        if fresh {
            self.view = Some(view.to_owned());
            self.seen.clear();
            self.arrived.clear();
        }
        for (id, backfill) in items {
            if !self.seen.insert(id.to_owned()) { continue; }
            if !fresh && !backfill { self.arrived.entry(id.to_owned()).or_default().start(now, ARRIVE_MS); }
        }
    }

    pub fn observe<'a>(&mut self, view: &str, ids: impl IntoIterator<Item = &'a str>, now: Instant) {
        self.observe_flagged(view, ids.into_iter().map(|id| (id, false)), now);
    }

    /// 这条消息此刻的浮现状态；没在播（旧消息、已播完）返回 `None`。
    pub fn frame(&self, id: &str, now: Instant) -> Option<ArrivalFrame> {
        let e = self.arrived.get(id)?.raw(now).map(ease_tongxi)?;
        Some(ArrivalFrame { opacity: e, offset_y: lerp(ARRIVE_DY, 0.0, e), scale: lerp(ARRIVE_SCALE, 1.0, e) })
    }

    pub fn animating(&self, now: Instant) -> bool { self.arrived.values().any(|t| t.active(now)) }

    /// 清掉播完的记录（`seen` 保留，不会重播）。
    pub fn gc(&mut self, now: Instant) { self.arrived.retain(|_, t| t.active(now)); }
}

// ---------------------------------------------------------------------------------------------------------------------
// 弹窗 / 抽屉 / 吐司入场
// ---------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind { Modal, Drawer, Toast }

impl OverlayKind {
    fn ms(self) -> f32 { match self { Self::Modal | Self::Toast => 220.0, Self::Drawer => 240.0 } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayFrame { pub backdrop_alpha: f32, pub opacity: f32, pub offset_x: f32, pub offset_y: f32 }

impl OverlayFrame {
    pub const REST: Self = Self { backdrop_alpha: 1.0, opacity: 1.0, offset_x: 0.0, offset_y: 0.0 };
}

#[derive(Clone, Copy)]
pub struct OverlayAnim { kind: OverlayKind, t: Timed }

impl OverlayAnim {
    pub fn start(kind: OverlayKind, now: Instant) -> Self {
        let mut t = Timed::default();
        t.start(now, kind.ms());
        Self { kind, t }
    }
    pub fn animating(&self, now: Instant) -> bool { self.t.active(now) }
    pub fn frame(&self, now: Instant) -> OverlayFrame {
        let e = self.t.eased(now);
        let (dx, dy) = match self.kind { OverlayKind::Modal => (0.0, 12.0), OverlayKind::Drawer => (36.0, 0.0), OverlayKind::Toast => (0.0, 10.0) };
        OverlayFrame { backdrop_alpha: e, opacity: e, offset_x: lerp(dx, 0.0, e), offset_y: lerp(dy, 0.0, e) }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 周期呼吸 / 流光 / 闪烁
// ---------------------------------------------------------------------------------------------------------------------

pub const PULSE_MEMBER_MS: f32 = 1600.0; // member-pulse / thought-pulse 状态点
pub const PULSE_CALL_MS: f32 = 2600.0; // plan-call：等你确认节点
pub const FLOW_SPEED_PX_S: f32 = 12.0 / 1.1; // plan-flow：1.1s 走一个 5+7 的虚线周期
pub const FLOW_CYCLE_PX: f32 = 12.0;
pub const FLASH_MS: f32 = 1600.0; // job-flash

pub struct PulseClock { origin: Instant }

impl PulseClock {
    pub fn new(origin: Instant) -> Self { Self { origin } }

    /// 0..1..0 的正弦呼吸，`period_ms` 一个来回；起点为 0、半程为 1（对应关键帧 `50%`）。
    pub fn pulse_01(&self, now: Instant, period_ms: f32) -> f32 {
        let phase = (now.saturating_duration_since(self.origin).as_secs_f32() * 1000.0 % period_ms) / period_ms;
        0.5 - 0.5 * (phase * TAU).cos()
    }

    /// 虚线相位，0..cycle 循环递增：把它当作虚线的起点偏移往前推，虚线就沿路径流动（等价 CSS `stroke-dashoffset` 走向 -cycle）。
    pub fn dash_offset(&self, now: Instant, speed_px_per_sec: f32, dash_cycle: f32) -> f32 {
        now.saturating_duration_since(self.origin).as_secs_f32() * speed_px_per_sec % dash_cycle
    }
}

/// job-flash：前 20% 迅速亮起、其后缓缓淡出；返回 0..1，播完为 0。
pub fn flash_alpha(started: Instant, now: Instant) -> f32 {
    let t = now.saturating_duration_since(started).as_secs_f32() * 1000.0 / FLASH_MS;
    if t >= 1.0 { 0.0 } else if t < 0.2 { ease_tongxi(t / 0.2) } else { 1.0 - ease_tongxi((t - 0.2) / 0.8) }
}

// ---------------------------------------------------------------------------------------------------------------------
// 统一控制器
// ---------------------------------------------------------------------------------------------------------------------

/// 跟着悬停来回的 CSS transition：0（没悬停）↔ 1（悬停），中途反向从当前值接着走，不跳。
/// `seen`：这一帧画到了没有；元素悬停着被换掉（切页）就收不到移出事件，帧尾把没画到的清掉，免得下次出来还停在悬停态。
#[derive(Clone, Copy, Default)]
struct HoverTween { on: bool, from: f32, t: Timed, seen: bool }

impl HoverTween {
    fn value(&self, now: Instant) -> f32 {
        let to = if self.on { 1.0 } else { 0.0 };
        self.t.raw(now).map_or(to, |t| lerp(self.from, to, ease_tongxi(t)))
    }
}

pub struct MotionController {
    hovers: HashMap<String, HoverTween>,
    pub view: ViewTransition,
    pub glider: SidebarGlider,
    pub arrivals: ArrivalTracker,
    pub pulse: PulseClock,
    pub disclosures: DisclosureTracker,
    folds: HashMap<String, FoldTransition>,
    overlays: HashMap<String, OverlayAnim>,
    flashes: HashMap<String, Instant>,
    now: Instant,
}

impl Default for MotionController { fn default() -> Self { Self::new(Instant::now()) } }

/// 还没到静止值时才加偏移：静止的元素原样返回，不去动它的定位。
/// 偏移用相对定位（`relative` + `top/left`），不影响兄弟布局；元素本身是 `absolute` 时请改用自己的 `left/top`。
fn shift<E: Styled>(el: E, opacity: f32, dx: f32, dy: f32) -> E {
    if opacity >= 0.999 && dx == 0.0 && dy == 0.0 { return el; }
    let el = el.opacity(opacity);
    if dx == 0.0 && dy == 0.0 { el } else { el.relative().left(px(dx)).top(px(dy)) }
}

impl MotionController {
    pub fn new(now: Instant) -> Self {
        Self {
            hovers: HashMap::new(),
            view: ViewTransition::default(),
            glider: SidebarGlider::default(),
            arrivals: ArrivalTracker::default(),
            pulse: PulseClock::new(now),
            disclosures: DisclosureTracker::default(),
            folds: HashMap::new(),
            overlays: HashMap::new(),
            flashes: HashMap::new(),
            now,
        }
    }

    /// `render` 开头调用：本帧所有 `apply_*` 都用同一个时刻，同一帧里各元素进度一致。
    pub fn sync(&mut self, now: Instant) { self.now = now; }
    pub fn now(&self) -> Instant { self.now }

    // ---- 状态入口 ----

    pub fn open_fold(&mut self, key: &str) {
        let now = self.now;
        self.folds.entry(key.to_owned()).or_insert_with(|| { let mut f = FoldTransition::default(); f.open(now); f });
    }
    pub fn close_fold(&mut self, key: &str) { self.folds.remove(key); }

    /// 幂等：第一次见到 `key` 才起播；关闭时必须 `close_overlay`，下次打开才会再播。
    pub fn open_overlay(&mut self, key: &str, kind: OverlayKind) {
        let now = self.now;
        self.overlays.entry(key.to_owned()).or_insert_with(|| OverlayAnim::start(kind, now));
    }
    pub fn close_overlay(&mut self, key: &str) { self.overlays.remove(key); }

    pub fn flash(&mut self, key: &str) { self.flashes.insert(key.to_owned(), self.now); }

    /// 悬停进出（`on_hover` 里调）：用真实时刻起播，`self.now` 是上一帧的，空闲久了会把过渡直接跳过。
    pub fn set_hover(&mut self, key: &str, on: bool, ms: f32) {
        let now = Instant::now();
        let h = self.hovers.entry(key.to_owned()).or_default();
        if h.on == on { return; }
        let mut t = Timed::default();
        t.start(now, ms);
        *h = HoverTween { on, from: h.value(now), t, seen: h.seen };
    }

    // ---- 取值 ----

    pub fn pulse_01(&self, period_ms: f32) -> f32 { self.pulse.pulse_01(self.now, period_ms) }
    pub fn dash_offset(&self, speed_px_per_sec: f32, dash_cycle: f32) -> f32 { self.pulse.dash_offset(self.now, speed_px_per_sec, dash_cycle) }
    /// 渲染时取：（是否悬停中，过渡进度 0..1）。
    pub fn hover(&mut self, key: &str) -> (bool, f32) {
        let now = self.now;
        self.hovers.get_mut(key).map_or((false, 0.0), |h| { h.seen = true; (h.on, h.value(now)) })
    }
    pub fn flash_alpha(&self, key: &str) -> f32 { self.flashes.get(key).map_or(0.0, |&s| flash_alpha(s, self.now)) }
    pub fn fold_frame(&self, key: &str) -> FoldFrame { self.folds.get(key).map_or(FoldFrame { opacity: 1.0, offset_y: 0.0 }, |f| f.frame(self.now)) }
    pub fn overlay_frame(&self, key: &str) -> OverlayFrame { self.overlays.get(key).map_or(OverlayFrame::REST, |o| o.frame(self.now)) }
    pub fn is_gliding(&self, level: usize) -> bool { self.glider.is_gliding(level, self.now) }

    // ---- 帧调度 ----

    /// 有没有必要再来一帧：任何过渡没播完。
    pub fn needs_frame(&self, now: Instant) -> bool {
        self.view.animating(now)
            || self.glider.animating(now)
            || self.arrivals.animating(now)
            || self.disclosures.animating(now)
            || self.folds.values().any(|f| f.animating(now))
            || self.overlays.values().any(|o| o.animating(now))
            || self.hovers.values().any(|h| h.t.active(now))
            || self.flashes.values().any(|&s| now.saturating_duration_since(s).as_secs_f32() * 1000.0 < FLASH_MS)
    }

    /// 清理播完的记录；返回是否需要下一帧。
    pub fn advance(&mut self, now: Instant) -> bool {
        self.now = now;
        self.arrivals.gc(now);
        self.flashes.retain(|_, &mut s| now.saturating_duration_since(s).as_secs_f32() * 1000.0 < FLASH_MS);
        self.hovers.retain(|_, h| std::mem::take(&mut h.seen));
        self.needs_frame(now)
    }

    // ---- 渲染包装 ----

    /// 换页后的新内容：淡入 + 上浮 8px。
    pub fn apply_view_enter<E: Styled>(&self, el: E) -> E {
        let f = self.view.frame(self.now);
        shift(el, f.opacity, 0.0, f.offset_y)
    }

    /// 盖在新页面上的薄雾（`color` 取页面底色）；静止时没有。放在内容之后、`absolute` 铺满。
    pub fn view_veil(&self, color: Hsla) -> Option<Div> {
        let a = self.view.frame(self.now).fog_veil_alpha;
        (a > 0.003).then(|| div().absolute().top_0().left_0().size_full().bg(color.opacity(a)))
    }

    /// 新到的消息：浮现；没在播的原样返回。
    pub fn apply_arrive<E: Styled>(&self, id: &str, el: E) -> E {
        match self.arrivals.frame(id, self.now) {
            Some(f) => shift(el, f.opacity, 0.0, f.offset_y),
            None => el,
        }
    }

    pub fn apply_fold_in<E: Styled>(&self, key: &str, el: E) -> E {
        let f = self.fold_frame(key);
        shift(el, f.opacity, 0.0, f.offset_y)
    }

    /// 弹窗卡片入场（首次调用起播）。遮罩用 `overlay_frame(key).backdrop_alpha` 乘自己的底色 alpha。
    pub fn apply_modal_in<E: Styled>(&mut self, key: &str, el: E) -> E { self.apply_overlay(key, OverlayKind::Modal, el) }
    /// 右侧成员面板抽屉：从右滑入。
    pub fn apply_drawer_in<E: Styled>(&mut self, key: &str, el: E) -> E { self.apply_overlay(key, OverlayKind::Drawer, el) }
    /// 底部吐司：上浮。
    pub fn apply_toast_in<E: Styled>(&mut self, key: &str, el: E) -> E { self.apply_overlay(key, OverlayKind::Toast, el) }

    fn apply_overlay<E: Styled>(&mut self, key: &str, kind: OverlayKind, el: E) -> E {
        self.open_overlay(key, kind);
        let f = self.overlay_frame(key);
        shift(el, f.opacity, f.offset_x, f.offset_y)
    }

    /// 侧栏滑块：只在滑行期间返回（此时该层的卡片底色要藏起来）。坐标是列表内容坐标，容器需 `relative`。
    pub fn render_glider(&self, level: usize, radius: f32, color: Hsla) -> Option<Div> {
        if !self.glider.is_gliding(level, self.now) { return None; }
        let r = self.glider.rect(level, self.now)?;
        Some(div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).rounded(px(radius)).bg(color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn hover_tween_eases_toward_target_and_rests_there() {
        let start = Instant::now();
        let mut t = Timed::default();
        t.start(start, 200.0);
        let out = HoverTween { on: false, from: 0.6, t, seen: false };
        assert!((out.value(start) - 0.6).abs() < 1e-6, "反向从当前值接着走");
        assert!((out.value(start + Duration::from_millis(100)) - lerp(0.6, 0.0, ease_tongxi(0.5))).abs() < 1e-6);
        assert_eq!(out.value(start + Duration::from_millis(200)), 0.0);
        assert_eq!(HoverTween::default().value(start), 0.0);
    }

    fn at(base: Instant, ms: u64) -> Instant { base + Duration::from_millis(ms) }

    #[test]
    fn ease_endpoints_monotonic_and_shape() {
        assert_eq!(ease_tongxi(0.0), 0.0);
        assert_eq!(ease_tongxi(1.0), 1.0);
        assert_eq!(ease_tongxi(-1.0), 0.0);
        assert_eq!(ease_tongxi(2.0), 1.0);
        let mut last = 0.0;
        for i in 1..=1000 {
            let v = ease_tongxi(i as f32 / 1000.0);
            assert!(v >= last - 1e-6, "非单调 @{i}");
            last = v;
        }
        // 参考值来自独立的二分求解 cubic-bezier(.2,.8,.2,1)：起步很快、中点已近终点。
        for (x, want) in [(0.1, 0.3967), (0.25, 0.7673), (0.5, 0.9461)] {
            assert!((ease_tongxi(x) - want).abs() < 2e-3, "x={x} got {}", ease_tongxi(x));
        }
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-6);
        assert_eq!((lerp(2.0, 4.0, 0.5), clamp01(1.5), clamp01(-0.2)), (3.0, 1.0, 0.0));
    }

    #[test]
    fn view_transition_runs_then_rests() {
        let b = Instant::now();
        let mut v = ViewTransition::default();
        assert!(!v.trigger("a", b), "第一次进来不播");
        assert!(!v.animating(b));
        assert!(v.frame(b).at_rest());
        assert!(!v.trigger("a", b), "同 key 不重播");
        assert!(v.trigger("b", b));
        let f0 = v.frame(b);
        assert_eq!((f0.opacity, f0.offset_y), (0.0, 8.0));
        assert!(f0.fog_veil_alpha > 0.4);
        let mid = v.frame(at(b, 100));
        assert!(mid.opacity > 0.0 && mid.opacity < 1.0 && mid.offset_y < 8.0 && mid.offset_y > 0.0);
        assert!(v.animating(at(b, 301)), "雾 300ms 后入场仍在播");
        assert_eq!(v.frame(at(b, 301)).fog_veil_alpha, 0.0);
        assert!(!v.animating(at(b, 421)));
        assert!(v.frame(at(b, 421)).at_rest());
    }

    #[test]
    fn glider_duration_formula() {
        assert_eq!(glide_duration_ms(0.0, 0.0), 260.0);
        assert_eq!(glide_duration_ms(0.0, 400.0), 360.0);
        assert_eq!(glide_duration_ms(900.0, 0.0), 460.0);
    }

    #[test]
    fn glider_snaps_first_then_glides_and_retargets_midway() {
        let b = Instant::now();
        let mut g = SidebarGlider::default();
        let r = |x, y, w, h| GliderRect { x, y, w, h };
        assert!(g.rect(0, b).is_none());
        g.set_target(0, r(0.0, 100.0, 212.0, 40.0), b);
        assert_eq!(g.rect(0, b), Some(r(0.0, 100.0, 212.0, 40.0)));
        assert!(!g.is_gliding(0, b), "首次落位不滑");
        // 同位置不重起
        g.set_target(0, r(0.0, 100.4, 212.0, 40.0), b);
        assert!(!g.animating(b));
        // 滑到 300：时长 260 + 200/4 = 310ms
        g.set_target(0, r(0.0, 300.0, 212.0, 40.0), b);
        assert!(g.is_gliding(0, b));
        assert_eq!(g.rect(0, b).unwrap().y, 100.0);
        let half = g.rect(0, at(b, 100)).unwrap().y;
        assert!(half > 100.0 && half < 300.0);
        assert!(g.is_gliding(0, at(b, 309)) && !g.is_gliding(0, at(b, 311)));
        assert_eq!(g.rect(0, at(b, 311)).unwrap().y, 300.0);
        // 半路改去 50：从当前位置接续，不跳
        g.set_target(0, r(0.0, 300.0, 212.0, 40.0), at(b, 400));
        g.set_target(0, r(0.0, 600.0, 212.0, 40.0), at(b, 400));
        let mid = g.rect(0, at(b, 500)).unwrap().y;
        let before = g.rect(0, at(b, 400)).unwrap().y;
        assert_eq!(before, 300.0);
        assert!(mid > 300.0 && mid < 600.0);
        g.set_target(0, r(0.0, 50.0, 212.0, 40.0), at(b, 500));
        assert!((g.rect(0, at(b, 500)).unwrap().y - mid).abs() < 0.01, "切目标瞬间位置连续");
        assert!(g.rect(0, at(b, 600)).unwrap().y < mid, "之后朝新目标走");
        // 两层互不影响
        assert!(g.rect(1, at(b, 500)).is_none());
        g.clear_target(0);
        assert!(g.rect(0, at(b, 500)).is_none() && !g.animating(at(b, 500)));
    }

    #[test]
    fn glider_height_change_alone_animates() {
        let b = Instant::now();
        let mut g = SidebarGlider::default();
        g.set_target(1, GliderRect { x: 42.0, y: 10.0, w: 170.0, h: 30.0 }, b);
        g.set_target(1, GliderRect { x: 42.0, y: 10.0, w: 170.0, h: 60.0 }, b);
        assert!(g.is_gliding(1, b));
        assert_eq!(g.rect(1, at(b, 1000)).unwrap().h, 60.0);
    }

    #[test]
    fn glider_module_x_stays_locked_and_cross_level_snaps_cleanly() {
        let b = Instant::now();
        let g = SidebarGlider::default();
        let card = |y| GliderRect { x: 0.0, y, w: 212.0, h: 60.0 };
        let module = |y| GliderRect { x: 41.6, y, w: 169.6, h: 32.0 };
        // 首次落位团队与子栏某会话：均不滑，且 prepaint 精确坐标不会误重起
        g.begin_target(LEVEL_CARD, "g1", card(200.0), b);
        g.commit_measured_target(LEVEL_CARD, card(199.2), b);
        g.begin_target(LEVEL_MODULE, "g1:claude-win-2", module(570.0), b);
        g.commit_measured_target(LEVEL_MODULE, module(566.4), b);
        assert!(!g.is_gliding(LEVEL_CARD, b) && !g.is_gliding(LEVEL_MODULE, b));

        // 团队内切换会话：est 与 exact 有 3px DPR 偏差时，begin + commit 仍保持 x=41.6 恒定，不向右也不向左偏
        let t0 = at(b, 100);
        g.begin_target(LEVEL_MODULE, "g1:claude-win-brain", module(366.0), t0);
        assert!(g.is_gliding(LEVEL_MODULE, t0));
        g.commit_measured_target(LEVEL_MODULE, module(364.8), t0);
        for ms in (0..=400).step_by(16) {
            let rect = g.rect(LEVEL_MODULE, at(t0, ms)).unwrap();
            assert!((rect.x - 41.6).abs() < 1e-4, "x drifted at +{ms}ms: {}", rect.x);
            assert!((rect.w - 169.6).abs() < 1e-4);
            assert!((rect.h - 32.0).abs() < 1e-4);
        }
        assert_eq!(g.rect(LEVEL_MODULE, at(t0, 400)).unwrap().y, 364.8);

        // 切到外层会话：LEVEL_MODULE 清除，LEVEL_CARD 纵向滑行
        let t1 = at(b, 600);
        g.begin_target(LEVEL_CARD, "direct-1", card(40.0), t1);
        g.clear_target(LEVEL_MODULE);
        assert!(g.is_gliding(LEVEL_CARD, t1));
        assert!(g.rect(LEVEL_MODULE, t1).is_none());
        assert!((g.rect(LEVEL_CARD, at(t1, 50)).unwrap().x - 0.0).abs() < 1e-4);

        // 再从外层会话切回团队内会话：LEVEL_MODULE 从 None 落位，不飞入；LEVEL_CARD 滑回来
        let t2 = at(b, 1200);
        g.begin_target(LEVEL_CARD, "g1", card(200.0), t2);
        g.begin_target(LEVEL_MODULE, "g1:team", module(265.0), t2);
        g.commit_measured_target(LEVEL_MODULE, module(264.0), t2);
        assert!(g.is_gliding(LEVEL_CARD, t2));
        assert!(!g.is_gliding(LEVEL_MODULE, t2));
    }

    #[test]
    fn fold_runs_240ms() {
        let b = Instant::now();
        let mut f = FoldTransition::default();
        assert_eq!(f.frame(b), FoldFrame { opacity: 1.0, offset_y: 0.0 });
        f.open(b);
        assert_eq!(f.frame(b), FoldFrame { opacity: 0.0, offset_y: -4.0 });
        assert!(f.animating(at(b, 239)) && !f.animating(at(b, 241)));
        assert_eq!(f.frame(at(b, 241)), FoldFrame { opacity: 1.0, offset_y: 0.0 });
    }

    #[test]
    fn arrivals_skip_history_but_play_new() {
        let b = Instant::now();
        let mut a = ArrivalTracker::default();
        a.observe("conv1", ["m1", "m2"], b);
        assert!(a.frame("m1", b).is_none(), "刚进会话已有消息不播");
        a.observe("conv1", ["m1", "m2", "m3"], at(b, 10));
        assert!(a.frame("m2", at(b, 10)).is_none());
        let f = a.frame("m3", at(b, 10)).unwrap();
        assert_eq!((f.opacity, f.offset_y), (0.0, 14.0));
        assert!(a.animating(at(b, 400)));
        // 补载的历史不播
        a.observe_flagged("conv1", [("old", true), ("m4", false)], at(b, 20));
        assert!(a.frame("old", at(b, 20)).is_none() && a.frame("m4", at(b, 20)).is_some());
        // 500ms 后结束、清理，但已见不重播
        assert!(a.frame("m3", at(b, 511)).is_none());
        a.gc(at(b, 600));
        assert!(!a.animating(at(b, 600)));
        a.observe("conv1", ["m3"], at(b, 700));
        assert!(a.frame("m3", at(b, 700)).is_none());
        // 切走再切回：当成新会话，历史一次性已见
        a.observe("conv2", ["x"], at(b, 800));
        a.observe("conv1", ["m1", "m2", "m3", "m4"], at(b, 900));
        assert!(!a.animating(at(b, 900)));
        a.observe("conv1", ["m1", "m2", "m3", "m4", "m5"], at(b, 950));
        assert!(a.frame("m5", at(b, 950)).is_some());
    }

    #[test]
    fn overlay_anims() {
        let b = Instant::now();
        let m = OverlayAnim::start(OverlayKind::Modal, b);
        assert_eq!(m.frame(b), OverlayFrame { backdrop_alpha: 0.0, opacity: 0.0, offset_x: 0.0, offset_y: 12.0 });
        assert!(m.animating(at(b, 219)) && !m.animating(at(b, 221)));
        assert_eq!(m.frame(at(b, 221)), OverlayFrame::REST);
        let d = OverlayAnim::start(OverlayKind::Drawer, b);
        assert_eq!((d.frame(b).offset_x, d.frame(b).offset_y), (36.0, 0.0));
        assert!(d.animating(at(b, 230)) && !d.animating(at(b, 241)));
        let t = OverlayAnim::start(OverlayKind::Toast, b);
        assert_eq!(t.frame(b).offset_y, 10.0);
        assert_eq!(t.frame(at(b, 300)), OverlayFrame::REST);
    }

    #[test]
    fn pulse_clock_phases() {
        let b = Instant::now();
        let p = PulseClock::new(b);
        assert!(p.pulse_01(b, 1600.0).abs() < 1e-6);
        assert!((p.pulse_01(at(b, 800), 1600.0) - 1.0).abs() < 1e-5);
        assert!(p.pulse_01(at(b, 1600), 1600.0).abs() < 1e-5);
        for ms in (0..5000).step_by(37) { let v = p.pulse_01(at(b, ms), 2600.0); assert!((0.0..=1.0).contains(&v)); }
        assert_eq!(p.dash_offset(b, FLOW_SPEED_PX_S, FLOW_CYCLE_PX), 0.0);
        assert!((p.dash_offset(at(b, 550), FLOW_SPEED_PX_S, FLOW_CYCLE_PX) - 6.0).abs() < 1e-3);
        assert!(p.dash_offset(at(b, 1100), FLOW_SPEED_PX_S, FLOW_CYCLE_PX) < 1e-3 || (p.dash_offset(at(b, 1100), FLOW_SPEED_PX_S, FLOW_CYCLE_PX) - 12.0).abs() < 1e-3);
        assert_eq!(flash_alpha(b, b), 0.0);
        assert!((flash_alpha(b, at(b, 320)) - 1.0).abs() < 1e-3, "20% 处最亮");
        assert!(flash_alpha(b, at(b, 800)) < 0.5);
        assert_eq!(flash_alpha(b, at(b, 1700)), 0.0);
    }

    #[test]
    fn controller_idle_requests_no_frames() {
        let b = Instant::now();
        let mut c = MotionController::new(b);
        assert!(!c.advance(b), "空闲不要帧");
        // 各类过渡
        c.view.trigger("a", b);
        c.view.trigger("b", b);
        assert!(c.needs_frame(at(b, 100)));
        assert!(!c.advance(at(b, 500)));
        c.sync(at(b, 600));
        c.open_fold("p1");
        c.open_overlay("dlg", OverlayKind::Modal);
        c.flash("job");
        c.arrivals.observe("s", ["a"], at(b, 600));
        c.arrivals.observe("s", ["a", "b"], at(b, 600));
        assert!(c.needs_frame(at(b, 700)));
        assert!(c.flash_alpha("job") < 0.01);
        // 弹窗/子栏播完后不再要帧；闪烁最久（1.6s）
        assert!(c.advance(at(b, 1000)), "闪烁还在播");
        assert!(!c.advance(at(b, 2300)), "全部播完回到静止");
        // 幂等：开着的弹窗再次 open 不重播
        c.open_overlay("dlg", OverlayKind::Modal);
        assert_eq!(c.overlay_frame("dlg"), OverlayFrame::REST);
        c.close_overlay("dlg");
        c.sync(at(b, 3000));
        c.open_overlay("dlg", OverlayKind::Modal);
        assert!(c.needs_frame(at(b, 3001)));
        c.close_fold("p1");
        assert_eq!(c.fold_frame("p1"), FoldFrame { opacity: 1.0, offset_y: 0.0 });
    }

    #[test]
    fn controller_glider_drives_frames() {
        let b = Instant::now();
        let mut c = MotionController::new(b);
        c.glider.set_target(LEVEL_CARD, GliderRect { x: 0.0, y: 0.0, w: 212.0, h: 40.0 }, b);
        assert!(!c.needs_frame(b));
        c.glider.set_target(LEVEL_CARD, GliderRect { x: 0.0, y: 200.0, w: 212.0, h: 40.0 }, b);
        assert!(c.needs_frame(at(b, 100)));
        assert!(!c.needs_frame(at(b, 400)));
    }

    #[test]
    fn disclosure_tracker_opens_reverses_closes_and_settles() {
        let b = Instant::now();
        let c = MotionController::new(b);
        // 静止默认态不触发动画
        assert_eq!(c.disclosures.state("k1", false, b), DisclosureState::Closed);
        assert_eq!(c.disclosures.state("k1", true, b), DisclosureState::Open);
        assert!(!c.needs_frame(b));

        // 展开：0 -> 1，300ms
        c.disclosures.toggle("k1", true, 3, "v1".into(), b);
        assert!(c.needs_frame(at(b, 50)));
        let mid = match c.disclosures.state("k1", true, at(b, 100)) {
            DisclosureState::Animating { progress, opening } => {
                assert!(opening);
                assert!(progress > 0.0 && progress < 1.0);
                progress
            }
            other => panic!("expected animating, got {other:?}"),
        };
        assert_eq!(c.disclosures.take_remeasure_rows("v1", at(b, 100)), vec![3]);

        // 中途反向收起：从当前进度往回走，不跳回 1.0
        c.disclosures.toggle("k1", false, 3, "v1".into(), at(b, 100));
        match c.disclosures.state("k1", false, at(b, 150)) {
            DisclosureState::Animating { progress, opening } => {
                assert!(!opening);
                assert!(progress < mid && progress > 0.0);
            }
            other => panic!("expected reversing close, got {other:?}"),
        }

        // 播完后：返回一次收尾行号并清理，随后回到静止（0 帧）
        assert_eq!(c.disclosures.take_remeasure_rows("v1", at(b, 450)), vec![3]);
        assert_eq!(c.disclosures.state("k1", false, at(b, 450)), DisclosureState::Closed);
        assert!(c.disclosures.take_remeasure_rows("v1", at(b, 460)).is_empty());
        assert!(!c.needs_frame(at(b, 460)));

        // 切视图自动丢弃旧视图动画，不跨会话误触
        c.disclosures.toggle("k2", true, 7, "v1".into(), at(b, 500));
        assert!(c.disclosures.take_remeasure_rows("v2", at(b, 510)).is_empty());
        assert!(!c.needs_frame(at(b, 510)));

        // 非虚拟列表（如侧栏子栏）动画不产生 remeasure 行号，且不受切视图影响，播完自动清理
        c.disclosures.toggle_static("sidebar-subnav-g1", true, at(b, 600));
        assert!(c.needs_frame(at(b, 700)));
        assert!(c.disclosures.take_remeasure_rows("v2", at(b, 700)).is_empty());
        assert!(c.disclosures.take_remeasure_rows("v3", at(b, 950)).is_empty());
        assert!(!c.needs_frame(at(b, 950)));
    }
}
