//! 段落文字元素：网页里 <p> 加行内 <code>、<strong> 那样排一段字。GPUI 自带的文字一段只能一个字号、run 上也加不了内边距和圆角，
//! 所以这里自己来：各 run 分别 shape（行内代码用小一号的等宽字体），按字取宽度，自己折行（中文按字、英文按词、标点避头尾、
//! 超长的词按字硬断——同 overflow-wrap: anywhere），行内代码先画圆角底再画字，字间距逐字加。
//! 每一行每个字的位置留在 Layout 里，同时接入窗口级选区协调器（`SelectionLayer`），支持单段/跨段鼠标拖选、双击选词、三击选行、
//! I-beam 光标、柔和选区高亮与 `Ctrl+C` / 右键复制。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{Hash, Hasher},
    rc::Rc,
};

use gpui_kit::*;

use crate::ui::{HAND, MONO, SANS};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Plain,
    Bold,
    /// 行内代码（Markdown 反引号）：小一号等宽、带左右内边距和圆角淡紫底。
    Code,
    /// 块级等宽正文（代码块、思考过程、工具输入输出）：按原字号与给定颜色排，不画行内胶囊底。
    Mono,
    /// 手写标题字（品牌字）。
    Hand,
}

#[derive(Clone, Debug)]
pub struct Span { pub text: String, pub kind: Kind }

/// 行内代码（agent_transcript.css .agent-turn-text code + theme.css）：.9em 等宽、左右 4px 内边距、上下 1px、4px 圆角、淡紫白底、#57677b。
const CODE_PAD_X: f32 = 4.0;
const CODE_PAD_Y: f32 = 1.0;
const CODE_RADIUS: f32 = 4.0;
const CODE_BG: u32 = 0xf6f5fcd9;
const CODE_FG: u32 = 0x57677bff;
/// 选区高亮色（主题薰衣草紫 30% 透明，在浅底、代码底与 HUD 深底上都清晰且不盖字）。
const SEL_BG: u32 = 0x8c84c24d;

pub struct Paragraph {
    spans: Rc<Vec<Span>>,
    size: f32,
    line_height: f32,
    spacing: f32,
    weight: FontWeight,
    /// 一种颜色就全段同色；多种就逐字轮流取（「同席」两字各取渐变上的一段）。
    colors: Rc<Vec<Hsla>>,
    /// 块级（至少占满可用宽度）还是行内标签（按内容宽）。
    block: bool,
    /// 是否按容器宽度自动折行（代码块设为 false，配合外层 overflow_x_scroll 横向滚动）。
    wrap: bool,
    /// 是否参与页面文字拖选与复制（正文/代码块默认开启，装饰性标题/侧栏字母标关闭）。
    selectable: bool,
    /// 行内代码的底：成员回复里 0xf6f5fcd9，聊天气泡里 rgb(246 246 252 / .62)（theme.css 的 .bubble.markdown code）。
    code_bg: u32,
}

impl Paragraph {
    /// 一段正文：占满可用宽度、折行、可选中复制。
    pub fn new(spans: Vec<Span>, size: f32, line_height: f32, color: Hsla) -> Self {
        Self {
            spans: Rc::new(spans),
            size,
            line_height,
            spacing: 0.,
            weight: FontWeight::NORMAL,
            colors: Rc::new(vec![color]),
            block: true,
            wrap: true,
            selectable: true,
            code_bg: CODE_BG,
        }
    }
    /// 自动折行的等宽正文（成员思考过程、工具输入输出等）：按原字号与给定颜色排，可选中复制。
    pub fn mono(text: impl Into<String>, size: f32, line_height: f32, color: Hsla) -> Self {
        let clean = normalize_newlines(text.into());
        Self::new(vec![Span { text: clean, kind: Kind::Mono }], size, line_height, color)
    }
    /// 不折行的等宽代码块（Markdown 围栏代码）：短行撑满容器宽方便从行尾拖选，长行按自然宽触发横向滚动。
    pub fn code_block(text: impl Into<String>, size: f32, line_height: f32, color: Hsla) -> Self {
        let mut p = Self::mono(text, size, line_height, color);
        p.wrap = false;
        p
    }
    pub fn weight(mut self, weight: FontWeight) -> Self { self.weight = weight; self }
    pub fn code_bg(mut self, rgba: u32) -> Self { self.code_bg = rgba; self }
    #[allow(dead_code)]
    pub fn selectable(mut self, selectable: bool) -> Self { self.selectable = selectable; self }
    /// 行内的一小块（按内容宽、不折行）：本机文件链接要和文字同行时，文字切成小块摆进 flex-wrap 里。
    pub fn inline(spans: Vec<Span>, size: f32, line_height: f32, color: Hsla) -> Self {
        let mut p = Self::new(spans, size, line_height, color);
        p.block = false;
        p.wrap = false;
        p
    }
    /// 带字间距的手写短标签（侧栏品牌字）：按内容宽，不折行，不参与正文拖选。
    pub fn letters(text: &str, size: f32, line_height: f32, spacing: f32, colors: Vec<Hsla>) -> Self {
        Self {
            spans: Rc::new(vec![Span { text: text.into(), kind: Kind::Hand }]),
            size,
            line_height,
            spacing,
            weight: FontWeight::NORMAL,
            colors: Rc::new(colors),
            block: false,
            wrap: false,
            selectable: false,
            code_bg: CODE_BG,
        }
    }
}

fn normalize_newlines(s: String) -> String {
    if !s.contains('\r') {
        return s;
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// 折行用的一个字：属于哪个 span、在 span 文本里的字节位置、占多宽（含字间距和行内代码的内边距）。
#[derive(Clone, Copy, Debug)]
pub struct Glyph { pub ch: char, pub span: usize, pub byte: usize, pub advance: f32, pub pad_before: f32 }

#[derive(Clone, Debug, PartialEq)]
pub struct Line { pub start: usize, pub end: usize, pub width: f32 }

/// 排好的一段：所有字、各行范围；每行每个字左边缘的 x（供选中复制命中测试与选区绘制）。
pub struct Layout { pub width: f32, pub glyphs: Vec<Glyph>, pub lines: Vec<Line>, pub xs: Vec<Vec<f32>> }

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}
/// 不能放在行首的（收尾标点）、不能放在行末的（开头标点）。
fn no_line_start(c: char) -> bool { "，。、；：！？）」』》〉】〕…—”’,.;:!?)]}%".contains(c) }
fn no_line_end(c: char) -> bool { "（「『《〈【〔“‘([{".contains(c) }

/// prev 后面能不能断行：空格后、中日文字前后、连字符（夹在字母数字之间）后；标点避头尾。
pub fn can_break(prev: char, next: char) -> bool {
    if no_line_start(next) || no_line_end(prev) { return false; }
    if prev == ' ' || prev == '\t' { return next != ' '; }
    if is_cjk(prev) || is_cjk(next) { return true; }
    prev == '-' && next.is_alphanumeric()
}

/// 贪心折行。宽度超了就回到最近的断点；一个断点都没有（超长单词、长路径）就在这个字前面硬断。
/// 行末的空格挂在行外，不占宽度；'\n' 强制换行。
pub fn break_lines(glyphs: &[Glyph], width: f32) -> Vec<Line> {
    let mut lines = Vec::new();
    let (mut start, mut x) = (0usize, 0f32);
    let mut last_break: Option<usize> = None;
    let trimmed = |s: usize, e: usize| { let mut e = e; while e > s && glyphs[e - 1].ch == ' ' { e -= 1; } glyphs[s..e].iter().map(|g| g.advance).sum::<f32>() };
    let mut i = 0;
    while i < glyphs.len() {
        let g = glyphs[i];
        if g.ch == '\n' {
            lines.push(Line { start, end: i, width: trimmed(start, i) });
            start = i + 1; x = 0.; last_break = None; i += 1;
            continue;
        }
        if x + g.advance > width + 0.01 && i > start && g.ch != ' ' {
            let at = last_break.filter(|b| *b > start).unwrap_or(i);
            lines.push(Line { start, end: at, width: trimmed(start, at) });
            start = at;
            x = glyphs[start..i].iter().map(|g| g.advance).sum();
            last_break = None;
            continue; // 当前字按新行重新判断（新行里它前面那几个字可能又放不下）
        }
        x += g.advance;
        if let Some(next) = glyphs.get(i + 1) { if can_break(g.ch, next.ch) { last_break = Some(i + 1); } }
        i += 1;
    }
    lines.push(Line { start, end: glyphs.len(), width: trimmed(start, glyphs.len()) });
    lines
}

fn font_for(kind: Kind, weight: FontWeight) -> Font {
    let mut f = font(match kind { Kind::Code | Kind::Mono => MONO, Kind::Hand => HAND, _ => SANS });
    f.weight = if kind == Kind::Bold { FontWeight::BOLD } else { weight };
    f
}
fn run(len: usize, kind: Kind, weight: FontWeight, color: Hsla) -> TextRun {
    TextRun { len, font: font_for(kind, weight), color, background_color: None, underline: None, strikethrough: None }
}

impl Paragraph {
    fn code_size(&self) -> f32 { self.size * 0.9 }
    fn span_size(&self, kind: Kind) -> f32 { if kind == Kind::Code { self.code_size() } else { self.size } }

    /// 每个 span 整段 shape 一次，从里面读出每个字的起点，换算成每个字的宽度。
    fn glyphs(&self, window: &Window) -> Vec<Glyph> {
        let ts = window.text_system();
        let mut out = Vec::new();
        for (si, span) in self.spans.iter().enumerate() {
            let text: String = span.text.replace('\n', " "); // 量宽时换行先当空格（同字节长度），排的时候再按 '\n' 断
            if text.is_empty() { continue; }
            let layout = ts.layout_line(&text, px(self.span_size(span.kind)), &[run(text.len(), span.kind, self.weight, black())], None);
            let chars: Vec<(usize, char)> = span.text.char_indices().collect();
            let code = span.kind == Kind::Code;
            for (k, (byte, ch)) in chars.iter().enumerate() {
                let next = chars.get(k + 1).map_or(text.len(), |c| c.0);
                let mut advance = f32::from(layout.x_for_index(next) - layout.x_for_index(*byte)) + self.spacing;
                let pad_before = if code && k == 0 { CODE_PAD_X } else { 0. };
                advance += pad_before + if code && k + 1 == chars.len() { CODE_PAD_X } else { 0. };
                out.push(Glyph { ch: *ch, span: si, byte: *byte, advance: if *ch == '\n' { 0. } else { advance }, pad_before });
            }
        }
        out
    }

    fn layout(&self, width: Option<f32>, window: &Window) -> Layout {
        let glyphs = self.glyphs(window);
        let lines = match (self.wrap, width) {
            (true, Some(w)) => break_lines(&glyphs, w),
            _ => break_lines(&glyphs, f32::INFINITY),
        };
        let xs = lines.iter().map(|l| {
            let mut x = 0.;
            glyphs[l.start..l.end].iter().map(|g| { let at = x + g.pad_before; x += g.advance; at }).collect()
        }).collect();
        let natural = lines.iter().map(|l| l.width).fold(0., f32::max);
        let out_width = if self.block {
            if self.wrap {
                width.unwrap_or(natural)
            } else {
                natural.max(width.unwrap_or(0.))
            }
        } else {
            natural
        };
        Layout { width: out_width, glyphs, lines, xs }
    }
}

// ---------------- 窗口级文字选区与复制协调器 ----------------

#[derive(Clone, Copy, Debug)]
struct GlyphMeta {
    ch: char,
    advance: f32,
    pad_before: f32,
}

/// 段落在帧内的稳定身份：整段哈希 + 首段前缀哈希（流式追加时前缀不变，仍能贴住同一段）+ 同内容序号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParaKey {
    full_hash: u64,
    prefix_hash: u64,
    dup_idx: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Endpoint {
    key: ParaKey,
    glyph: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    Char,
    Word,
    Line,
}

struct ParaEntry {
    key: ParaKey,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    hitbox: Hitbox,
    line_height: f32,
    block: bool,
    glyphs: Vec<GlyphMeta>,
    lines: Vec<Line>,
    xs: Vec<Vec<f32>>,
}

impl ParaEntry {
    fn slice_text(&self, start: usize, end: usize) -> String {
        let s = start.min(self.glyphs.len());
        let e = end.min(self.glyphs.len());
        if s >= e {
            return String::new();
        }
        self.glyphs[s..e].iter().map(|g| g.ch).collect()
    }
}

#[derive(Default)]
struct WindowSelection {
    /// prepaint 阶段按绘制顺序收集的本帧所有可选段落。
    building_paras: Vec<ParaEntry>,
    building_dups: HashMap<u64, u16>,
    /// 当前帧定格的可选段落（paint 起点从 building_paras 切入，供命中测试与选区绘制）。
    paras: Vec<ParaEntry>,
    /// 与 `paras` 一一对应的本帧选中字元区间（已归一化 start < end）。
    resolved_ranges: Vec<Option<(usize, usize)>>,
    anchor: Option<Endpoint>,
    focus: Option<Endpoint>,
    /// 双击/三击起拖时记住最初锁定的词/行区间，向任意方向拖都能保留起始词/行。
    anchor_span: Option<(Endpoint, Endpoint)>,
    dragging: bool,
    drag_mode: DragMode,
    /// 最近一次有效选区拼出的纯文本（即使起点随后滚出虚拟列表视口，Ctrl+C 仍可复制）。
    cached_text: String,
    /// 当前主视图键；切换会话/页面时自动清空旧选区。
    view_key: String,
}

impl Default for DragMode {
    fn default() -> Self { Self::Char }
}

impl WindowSelection {
    fn begin_prepaint(&mut self) {
        self.building_paras.clear();
        self.building_dups.clear();
    }

    fn push_para(
        &mut self,
        bounds: Bounds<Pixels>,
        visible: Bounds<Pixels>,
        hitbox: Hitbox,
        line_height: f32,
        block: bool,
        layout: &Layout,
    ) -> usize {
        let (full_hash, prefix_hash) = hash_glyphs(&layout.glyphs);
        let dup = self.building_dups.entry(full_hash).or_insert(0);
        let dup_idx = *dup;
        *dup = dup.saturating_add(1);
        let glyphs = layout
            .glyphs
            .iter()
            .map(|g| GlyphMeta { ch: g.ch, advance: g.advance, pad_before: g.pad_before })
            .collect();
        let idx = self.building_paras.len();
        self.building_paras.push(ParaEntry {
            key: ParaKey { full_hash, prefix_hash, dup_idx },
            bounds,
            visible,
            hitbox,
            line_height,
            block,
            glyphs,
            lines: layout.lines.clone(),
            xs: layout.xs.clone(),
        });
        idx
    }

    fn finish_prepaint_and_resolve(&mut self) {
        std::mem::swap(&mut self.paras, &mut self.building_paras);
        self.building_paras.clear();
        self.building_dups.clear();
        self.recompute_resolved();
    }

    fn clear(&mut self) -> bool {
        let had = self.anchor.is_some() || self.focus.is_some() || !self.cached_text.is_empty() || self.dragging;
        self.anchor = None;
        self.focus = None;
        self.anchor_span = None;
        self.dragging = false;
        self.drag_mode = DragMode::Char;
        self.cached_text.clear();
        self.resolved_ranges.clear();
        had
    }

    fn find_para(&self, key: ParaKey) -> Option<usize> {
        self.paras
            .iter()
            .position(|p| p.key.full_hash == key.full_hash && p.key.dup_idx == key.dup_idx)
            .or_else(|| {
                self.paras
                    .iter()
                    .position(|p| p.key.prefix_hash == key.prefix_hash && p.key.dup_idx == key.dup_idx)
            })
    }

    fn recompute_resolved(&mut self) {
        self.resolved_ranges.clear();
        let (Some(a), Some(f)) = (self.anchor, self.focus) else {
            return;
        };
        let (Some(ai), Some(fi)) = (self.find_para(a.key), self.find_para(f.key)) else {
            return;
        };
        let ag = a.glyph.min(self.paras[ai].glyphs.len());
        let fg = f.glyph.min(self.paras[fi].glyphs.len());
        let (start, end) = if (ai, ag) <= (fi, fg) { ((ai, ag), (fi, fg)) } else { ((fi, fg), (ai, ag)) };
        if start == end {
            self.cached_text.clear();
            return;
        }
        self.resolved_ranges.resize(self.paras.len(), None);
        for i in start.0..=end.0 {
            let s = if i == start.0 { start.1 } else { 0 };
            let e = if i == end.0 { end.1 } else { self.paras[i].glyphs.len() };
            if s < e {
                self.resolved_ranges[i] = Some((s, e));
            }
        }
        self.cached_text = extract_selected_text(&self.paras, start, end);
    }

    fn hovered_para_hit(&self, pos: Point<Pixels>, window: &Window) -> Option<(usize, usize)> {
        // 逆序查找：后画的浮层/气泡优先命中，且只认真实未被遮挡的 hitbox。
        for (idx, p) in self.paras.iter().enumerate().rev() {
            if !p.visible.is_empty() && p.hitbox.is_hovered(window) {
                let g = hit_test_para(&p.glyphs, &p.lines, &p.xs, p.bounds.origin, p.line_height, pos);
                return Some((idx, g));
            }
        }
        None
    }

    fn drag_hit(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        hit_test_all(&self.paras, pos)
    }

    fn apply_unit_selection(&mut self, idx: usize, glyph: usize, mode: DragMode) {
        let p = &self.paras[idx];
        let (s, e) = match mode {
            DragMode::Char => (glyph, glyph),
            DragMode::Word => word_bounds(&p.glyphs, glyph),
            DragMode::Line => logical_line_bounds(&p.glyphs, glyph),
        };
        let start = Endpoint { key: p.key, glyph: s };
        let end = Endpoint { key: p.key, glyph: e };
        self.anchor = Some(start);
        self.focus = Some(end);
        self.anchor_span = if mode == DragMode::Char { None } else { Some((start, end)) };
        self.drag_mode = mode;
        self.dragging = true;
        self.recompute_resolved();
    }

    fn extend_to(&mut self, idx: usize, glyph: usize) -> bool {
        let p = &self.paras[idx];
        let (next_anchor, next_focus) = match (self.drag_mode, self.anchor_span) {
            (DragMode::Char, _) | (_, None) => (self.anchor, Some(Endpoint { key: p.key, glyph })),
            (mode, Some((span_s, span_e))) => {
                let (us, ue) = match mode {
                    DragMode::Word => word_bounds(&p.glyphs, glyph),
                    DragMode::Line => logical_line_bounds(&p.glyphs, glyph),
                    DragMode::Char => (glyph, glyph),
                };
                let cur_s = Endpoint { key: p.key, glyph: us };
                let cur_e = Endpoint { key: p.key, glyph: ue };
                let ai = self.find_para(span_s.key);
                let before_anchor = ai.is_some_and(|a_idx| (idx, us) < (a_idx, span_s.glyph));
                if before_anchor {
                    (Some(span_e), Some(cur_s))
                } else {
                    (Some(span_s), Some(cur_e))
                }
            }
        };
        if self.anchor == next_anchor && self.focus == next_focus {
            return false;
        }
        self.anchor = next_anchor;
        self.focus = next_focus;
        self.recompute_resolved();
        true
    }
}

#[derive(Default)]
struct SelectionGlobal {
    windows: RefCell<HashMap<WindowId, WindowSelection>>,
}
impl Global for SelectionGlobal {}

thread_local! {
    /// 同一次左键按下事件内，内层 `scrollable_box` 是否已接管焦点（避免外层 `msg-area` 或 `SelectionLayer` 抢回焦点）。
    static INNER_FOCUS_CLAIMED: Cell<bool> = const { Cell::new(false) };
    /// 同一次左键按下事件内，外层 `msg-area` 是否已接管焦点。
    static LIST_FOCUS_CLAIMED: Cell<bool> = const { Cell::new(false) };
}

pub fn mark_inner_focus_claimed() { INNER_FOCUS_CLAIMED.with(|c| c.set(true)); }
pub fn inner_focus_claimed() -> bool { INNER_FOCUS_CLAIMED.with(|c| c.get()) }
pub fn mark_list_focus_claimed() { LIST_FOCUS_CLAIMED.with(|c| c.set(true)); }
fn reset_focus_claims() {
    INNER_FOCUS_CLAIMED.with(|c| c.set(false));
    LIST_FOCUS_CLAIMED.with(|c| c.set(false));
}
fn any_focus_claimed() -> bool {
    INNER_FOCUS_CLAIMED.with(|c| c.get()) || LIST_FOCUS_CLAIMED.with(|c| c.get())
}

fn ensure_global(cx: &mut App) {
    if !cx.has_global::<SelectionGlobal>() {
        cx.set_global(SelectionGlobal::default());
    }
}

fn with_win_sel<R>(window: &Window, cx: &App, f: impl FnOnce(&WindowSelection) -> R) -> Option<R> {
    let g = cx.try_global::<SelectionGlobal>()?;
    let map = g.windows.borrow();
    map.get(&window.window_handle().window_id()).map(f)
}

fn with_win_sel_mut<R>(window: &Window, cx: &mut App, f: impl FnOnce(&mut WindowSelection) -> R) -> R {
    ensure_global(cx);
    let wid = window.window_handle().window_id();
    let g = cx.global::<SelectionGlobal>();
    let mut map = g.windows.borrow_mut();
    let sel = map.entry(wid).or_default();
    f(sel)
}

/// 当前窗口已选中的纯文本（无选区返回空串）。
pub fn selected_text(window: &Window, cx: &App) -> String {
    with_win_sel(window, cx, |s| s.cached_text.clone()).unwrap_or_default()
}

pub fn has_selection(window: &Window, cx: &App) -> bool {
    with_win_sel(window, cx, |s| !s.cached_text.is_empty()).unwrap_or(false)
}

/// 把当前选区复制到系统剪贴板；没有选区时返回 `false`（让输入框等自行处理 `Ctrl+C`）。
pub fn copy_selection(window: &Window, cx: &mut App) -> bool {
    let text = selected_text(window, cx);
    if text.is_empty() {
        return false;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    true
}

/// 清空当前窗口的文字选区。
pub fn clear_selection(window: &mut Window, cx: &mut App) {
    let cleared = with_win_sel_mut(window, cx, |s| s.clear());
    if cleared {
        window.refresh();
    }
}

/// 切换会话或主页面时自动清掉上一页残留的选区。
pub fn sync_view_key(window: &Window, view_key: &str, cx: &mut App) {
    with_win_sel_mut(window, cx, |s| {
        if s.view_key != view_key {
            s.view_key.clear();
            s.view_key.push_str(view_key);
            s.clear();
        }
    });
}

/// 挂在窗口根容器第一个子位的零尺寸选区协调层：
/// - `prepaint` 阶段重置本帧段落收集表；
/// - `paint` 阶段定格段落、计算各段选中范围，并挂载窗口级鼠标拖选/双击/三击监听。
pub struct SelectionLayer {
    root_focus: FocusHandle,
}

impl SelectionLayer {
    pub fn new(root_focus: FocusHandle) -> Self {
        Self { root_focus }
    }
}

impl Element for SelectionLayer {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { Some("tongxi-text-selection-layer".into()) }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        with_win_sel_mut(window, cx, |s| s.begin_prepaint());
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        with_win_sel_mut(window, cx, |s| s.finish_prepaint_and_resolve());

        let root_focus = self.root_focus.clone();
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if ev.button != MouseButton::Left {
                return;
            }
            if phase.capture() {
                reset_focus_claims();
                // 非 Shift 扩展时先清旧选区：点进输入框、按钮或空白处都会立刻退选。
                if !(ev.click_count == 1 && ev.modifiers.shift) {
                    let had = with_win_sel_mut(window, cx, |s| s.clear());
                    if had {
                        window.refresh();
                    }
                }
                return;
            }
            // Bubble 阶段：已经被 Scrollbar / Input / 浮层菜单 stop_propagation 的点击不会走到这里。
            let hit = with_win_sel(window, cx, |s| s.hovered_para_hit(ev.position, window)).flatten();
            let Some((idx, glyph)) = hit else { return };

            // 若内层 scrollable_box 或 msg-area 没接管焦点，把焦点切到窗口根，确保输入框失焦且 Ctrl+C 必达。
            if !any_focus_claimed() {
                window.focus(&root_focus, cx);
            }

            with_win_sel_mut(window, cx, |s| {
                if ev.click_count == 1 && ev.modifiers.shift && s.anchor.is_some() {
                    s.drag_mode = DragMode::Char;
                    s.anchor_span = None;
                    s.dragging = true;
                    s.extend_to(idx, glyph);
                } else {
                    let mode = match ev.click_count {
                        0 | 1 => DragMode::Char,
                        2 => DragMode::Word,
                        _ => DragMode::Line,
                    };
                    s.apply_unit_selection(idx, glyph, mode);
                }
            });
            window.refresh();
        });

        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let dragging = with_win_sel(window, cx, |s| s.dragging).unwrap_or(false);
            if !dragging {
                return;
            }
            if !ev.dragging() {
                with_win_sel_mut(window, cx, |s| { s.dragging = false; });
                return;
            }
            let changed = with_win_sel_mut(window, cx, |s| {
                if let Some((idx, glyph)) = s.drag_hit(ev.position) {
                    s.extend_to(idx, glyph)
                } else {
                    false
                }
            });
            if changed {
                window.refresh();
            }
        });

        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
            if ev.button != MouseButton::Left || !phase.bubble() {
                return;
            }
            let changed = with_win_sel_mut(window, cx, |s| {
                if !s.dragging {
                    return false;
                }
                s.dragging = false;
                if s.anchor == s.focus {
                    s.clear();
                }
                true
            });
            if changed {
                window.refresh();
            }
        });
    }
}

fn hash_glyphs(glyphs: &[Glyph]) -> (u64, u64) {
    let mut full = std::collections::hash_map::DefaultHasher::new();
    let mut prefix = std::collections::hash_map::DefaultHasher::new();
    for (i, g) in glyphs.iter().enumerate() {
        g.ch.hash(&mut full);
        if i < 48 {
            g.ch.hash(&mut prefix);
        }
    }
    glyphs.len().hash(&mut full);
    (full.finish(), prefix.finish())
}

/// 窗口坐标 -> 单段内的字元插入位 `0..=glyphs.len()`。
fn hit_test_para(
    glyphs: &[GlyphMeta],
    lines: &[Line],
    xs: &[Vec<f32>],
    origin: Point<Pixels>,
    line_height: f32,
    pos: Point<Pixels>,
) -> usize {
    if lines.is_empty() || glyphs.is_empty() {
        return 0;
    }
    let lx = f32::from(pos.x - origin.x);
    let ly = f32::from(pos.y - origin.y);
    if ly < 0. {
        return 0;
    }
    let li = ((ly / line_height.max(1.)).floor() as usize).min(lines.len() - 1);
    if ly >= lines.len() as f32 * line_height {
        return glyphs.len();
    }
    let line = &lines[li];
    let row_xs = &xs[li];
    for k in line.start..line.end {
        let g = glyphs[k];
        let left = row_xs[k - line.start] - g.pad_before;
        if lx < left + g.advance * 0.5 {
            return k;
        }
    }
    line.end
}

/// 跨段落拖动命中：先找直接落在可见框内的段落，否则按同行水平最近 / 上下间隔吸附，保证跨段、跨行拖选不跳动。
fn hit_test_all(paras: &[ParaEntry], pos: Point<Pixels>) -> Option<(usize, usize)> {
    // 1. 直接落在某个可见段落内（逆序以照顾浮层）
    for (idx, p) in paras.iter().enumerate().rev() {
        if !p.visible.is_empty() && p.visible.contains(&pos) {
            return Some((idx, hit_test_para(&p.glyphs, &p.lines, &p.xs, p.bounds.origin, p.line_height, pos)));
        }
    }

    let py = f32::from(pos.y);
    let px_val = f32::from(pos.x);

    // 2. 落在同一水平带内（行内碎片间隙、气泡左右空白、表格同行单元格之间）
    let mut best_row: Option<(f32, usize, usize)> = None;
    for (idx, p) in paras.iter().enumerate() {
        if p.visible.is_empty() { continue; }
        let top = f32::from(p.visible.top());
        let bot = f32::from(p.visible.bottom());
        if py >= top && py <= bot {
            let left = f32::from(p.visible.left());
            let right = f32::from(p.visible.right());
            let dist = if px_val < left { left - px_val } else if px_val > right { px_val - right } else { 0. };
            if best_row.is_none_or(|(d, _, _)| dist < d) {
                let g = hit_test_para(&p.glyphs, &p.lines, &p.xs, p.bounds.origin, p.line_height, pos);
                best_row = Some((dist, idx, g));
            }
        }
    }
    if let Some((_, idx, g)) = best_row {
        return Some((idx, g));
    }

    // 3. 落在段落之间的垂直留白、或所有可见段落的上方/下方
    let mut above: Option<(f32, usize)> = None; // 距离 pos.y 最近的上方段落（bottom <= py）
    let mut below: Option<(f32, usize)> = None; // 距离 pos.y 最近的下方段落（top >= py）
    for (idx, p) in paras.iter().enumerate() {
        if p.visible.is_empty() { continue; }
        let top = f32::from(p.visible.top());
        let bot = f32::from(p.visible.bottom());
        if bot <= py {
            let d = py - bot;
            if above.is_none_or(|(bd, _)| d < bd) {
                above = Some((d, idx));
            }
        } else if top >= py {
            let d = top - py;
            if below.is_none_or(|(bd, _)| d < bd) {
                below = Some((d, idx));
            }
        }
    }
    match (above, below) {
        (None, Some((_, idx))) => Some((idx, 0)),
        (Some((_, idx)), None) => Some((idx, paras[idx].glyphs.len())),
        (Some((da, a_idx)), Some((db, b_idx))) => {
            if da <= db {
                Some((a_idx, paras[a_idx].glyphs.len()))
            } else {
                Some((b_idx, 0))
            }
        }
        (None, None) => None,
    }
}

/// 按字类别切词（双击选词用）：英文标识符、连续中日文字、空白、标点各成一段，不跨换行。
#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Cjk,
    Space,
    Punct,
    Newline,
}

fn char_class(c: char) -> CharClass {
    if c == '\n' {
        CharClass::Newline
    } else if c.is_whitespace() {
        CharClass::Space
    } else if is_cjk(c) {
        CharClass::Cjk
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn word_bounds(glyphs: &[GlyphMeta], at: usize) -> (usize, usize) {
    if glyphs.is_empty() {
        return (0, 0);
    }
    let idx = if at >= glyphs.len() { glyphs.len() - 1 } else if glyphs[at].ch == '\n' && at > 0 { at - 1 } else { at };
    let cls = char_class(glyphs[idx].ch);
    if cls == CharClass::Newline {
        return (idx, idx);
    }
    let mut s = idx;
    while s > 0 && char_class(glyphs[s - 1].ch) == cls {
        s -= 1;
    }
    let mut e = idx + 1;
    while e < glyphs.len() && char_class(glyphs[e].ch) == cls {
        e += 1;
    }
    (s, e)
}

/// 三击选一整逻辑行（两个 `\n` 之间）。
fn logical_line_bounds(glyphs: &[GlyphMeta], at: usize) -> (usize, usize) {
    if glyphs.is_empty() {
        return (0, 0);
    }
    let idx = at.min(glyphs.len().saturating_sub(1));
    let mut s = idx;
    while s > 0 && glyphs[s - 1].ch != '\n' {
        s -= 1;
    }
    let mut e = idx;
    while e < glyphs.len() && glyphs[e].ch != '\n' {
        e += 1;
    }
    (s, e)
}

/// 跨段落拼出可复制的纯文本：同行行内碎片无缝拼接、同行跨列表格插 `\t`、块间插 `\n`。
fn extract_selected_text(paras: &[ParaEntry], start: (usize, usize), end: (usize, usize)) -> String {
    let mut out = String::new();
    let mut prev: Option<&ParaEntry> = None;
    for (i, p) in paras.iter().enumerate().take(end.0 + 1).skip(start.0) {
        let s = if i == start.0 { start.1 } else { 0 };
        let e = if i == end.0 { end.1 } else { p.glyphs.len() };
        let chunk = p.slice_text(s, e);
        if chunk.is_empty() && s == e {
            continue;
        }
        if let Some(prev_p) = prev {
            let same_row = (f32::from(prev_p.bounds.origin.y) - f32::from(p.bounds.origin.y)).abs()
                < prev_p.line_height.max(1.) * 0.5
                && f32::from(p.bounds.left()) >= f32::from(prev_p.bounds.right()) - 2.0;
            if same_row {
                let gap = f32::from(p.bounds.left() - prev_p.bounds.right());
                if gap > 12.0 || prev_p.block || p.block {
                    out.push('\t');
                }
            } else {
                out.push('\n');
            }
        }
        out.push_str(&chunk);
        prev = Some(p);
    }
    out
}

/// 计算单行选区高亮的局部水平跨度 `(left_x, right_x)`。
fn selection_line_span(
    glyphs: &[Glyph],
    line: &Line,
    row_xs: &[f32],
    sel_start: usize,
    sel_end: usize,
) -> Option<(f32, f32)> {
    if sel_start >= sel_end {
        return None;
    }
    if line.start == line.end {
        return (sel_start <= line.start && line.start < sel_end).then_some((0.0, 6.0));
    }
    if sel_end <= line.start || sel_start >= line.end {
        return None;
    }
    let a = sel_start.max(line.start);
    let b = sel_end.min(line.end);
    let left = if a == line.start {
        0.0
    } else {
        row_xs[a - line.start] - glyphs[a].pad_before
    };
    let mut right = if b == line.end {
        let last = line.end - 1;
        row_xs[last - line.start] - glyphs[last].pad_before + glyphs[last].advance
    } else {
        row_xs[b - line.start] - glyphs[b].pad_before
    };
    if sel_end > line.end && glyphs.get(line.end).is_some_and(|g| g.ch == '\n') {
        right += 4.0;
    }
    (right > left).then_some((left, right))
}

type Shared = Rc<RefCell<Option<(f32, Layout)>>>;

pub struct ParaPrepaint {
    para_idx: Option<usize>,
    hitbox: Option<Hitbox>,
}

impl Element for Paragraph {
    type RequestLayoutState = Shared;
    type PrepaintState = ParaPrepaint;

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, Shared) {
        let shared: Shared = Rc::new(RefCell::new(None));
        let mut style = Style::default();
        if self.block && self.wrap {
            style.size.width = relative(1.).into();
        } else if self.block && !self.wrap {
            style.min_size.width = relative(1.).into();
        }
        let (state, this) = (shared.clone(), Paragraph { spans: self.spans.clone(), colors: self.colors.clone(), ..*self });
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.map(f32::from).or(match available.width { AvailableSpace::Definite(w) => Some(f32::from(w)), _ => None });
            let layout = this.layout(width, window);
            let size = size(px(layout.width), px(layout.lines.len() as f32 * this.line_height));
            *state.borrow_mut() = Some((width.unwrap_or(layout.width), layout));
            size
        });
        (id, shared)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut Shared, window: &mut Window, cx: &mut App) -> ParaPrepaint {
        let w = f32::from(bounds.size.width);
        let stale = state.borrow().as_ref().map_or(true, |(width, _)| self.block && self.wrap && (width - w).abs() > 0.5);
        if stale { *state.borrow_mut() = Some((w, self.layout(Some(w), window))); }
        if !self.selectable {
            return ParaPrepaint { para_idx: None, hitbox: None };
        }
        let visible = bounds.intersect(&window.content_mask().bounds);
        if visible.is_empty() {
            return ParaPrepaint { para_idx: None, hitbox: None };
        }
        let hitbox = window.insert_hitbox(visible, HitboxBehavior::Normal);
        let state_ref = state.borrow();
        let Some((_, layout)) = state_ref.as_ref() else {
            return ParaPrepaint { para_idx: None, hitbox: Some(hitbox) };
        };
        let para_idx = with_win_sel_mut(window, cx, |s| {
            s.push_para(bounds, visible, hitbox.clone(), self.line_height, self.block, layout)
        });
        ParaPrepaint { para_idx: Some(para_idx), hitbox: Some(hitbox) }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut Shared, prepaint: &mut ParaPrepaint, window: &mut Window, cx: &mut App) {
        if let Some(hitbox) = &prepaint.hitbox {
            window.set_cursor_style(CursorStyle::IBeam, hitbox);
        }
        let state = state.borrow();
        let Some((_, layout)) = state.as_ref() else { return };
        let lh = self.line_height;
        let ts = window.text_system().clone();
        let metrics = |kind: Kind| {
            let id = ts.resolve_font(&font_for(kind, self.weight));
            let size = px(self.span_size(kind));
            // gpui 给的下沉量在 Windows 上是负数；不取正，代码底框会矮一截、整体偏低。
            (f32::from(ts.ascent(id, size)), f32::from(ts.descent(id, size)).abs())
        };
        let (asc, desc) = metrics(Kind::Plain);
        let (code_asc, code_desc) = metrics(Kind::Code);
        // 同一行里正文和小一号的代码按基线对齐：先按正文字体算出这一行的基线。
        let baseline_in_line = (lh - (asc + desc)) / 2. + asc;

        // Pass 1：先画行内代码胶囊底，让选区高亮叠在胶囊底上、字在最上面，选中行内代码时依然清晰可见。
        if self.spans.iter().any(|s| s.kind == Kind::Code) {
            for (li, line) in layout.lines.iter().enumerate() {
                let top = f32::from(bounds.origin.y) + li as f32 * lh;
                let baseline = top + baseline_in_line;
                let mut k = line.start;
                while k < line.end {
                    let span_ix = layout.glyphs[k].span;
                    let mut e = k;
                    while e < line.end && layout.glyphs[e].span == span_ix && layout.glyphs[e].ch != '\n' { e += 1; }
                    if e == k { k += 1; continue; }
                    if self.spans[span_ix].kind == Kind::Code {
                        let x0 = f32::from(bounds.origin.x) + layout.xs[li][k - line.start];
                        let width: f32 = layout.glyphs[k..e].iter().map(|g| g.advance).sum::<f32>() - layout.glyphs[k].pad_before;
                        let left = x0 - layout.glyphs[k].pad_before;
                        let right = x0 + width;
                        let bg_top = baseline - code_asc - CODE_PAD_Y;
                        let bg = Bounds::new(point(px(left), px(bg_top)), size(px(right - left), px(code_asc + code_desc + CODE_PAD_Y * 2.)));
                        window.paint_quad(fill(bg, rgba(self.code_bg)).corner_radii(px(CODE_RADIUS)));
                    }
                    k = e;
                }
            }
        }

        // Pass 2：画选中高亮（仅在当前段命中选区时执行）。
        if let Some(sel) = prepaint.para_idx.and_then(|idx| {
            with_win_sel(window, cx, |s| s.resolved_ranges.get(idx).copied().flatten()).flatten()
        }) {
            let text_h = (self.size * 1.42).min(lh);
            let inset_y = ((lh - text_h) * 0.5).max(0.0);
            for (li, line) in layout.lines.iter().enumerate() {
                if let Some((lx, rx)) = selection_line_span(&layout.glyphs, line, &layout.xs[li], sel.0, sel.1) {
                    let top = f32::from(bounds.origin.y) + li as f32 * lh + inset_y;
                    let quad = Bounds::new(
                        point(bounds.origin.x + px(lx), px(top)),
                        size(px(rx - lx), px(text_h)),
                    );
                    window.paint_quad(fill(quad, rgba(SEL_BG)).corner_radii(px(2.5)));
                }
            }
        }

        // Pass 3：画全部文字。
        let mut colored = 0usize;
        for (li, line) in layout.lines.iter().enumerate() {
            let top = f32::from(bounds.origin.y) + li as f32 * lh;
            let baseline = top + baseline_in_line;
            let mut k = line.start;
            while k < line.end {
                // 一个片段：同一个 span 的连续几个字
                let span_ix = layout.glyphs[k].span;
                let mut e = k;
                while e < line.end && layout.glyphs[e].span == span_ix && layout.glyphs[e].ch != '\n' { e += 1; }
                if e == k { k += 1; continue; }
                let span = &self.spans[span_ix];
                let x0 = f32::from(bounds.origin.x) + layout.xs[li][k - line.start];
                let text_end = layout.glyphs.get(e).filter(|g| g.span == span_ix).map_or(span.text.len(), |g| g.byte);
                let piece = &span.text[layout.glyphs[k].byte..text_end];
                let piece = piece.trim_end_matches('\n');
                if span.kind == Kind::Code {
                    let origin_y = baseline - ((lh - (code_asc + code_desc)) / 2. + code_asc);
                    let shaped = ts.shape_line(piece.to_string().into(), px(self.code_size()), &[run(piece.len(), Kind::Code, self.weight, rgba(CODE_FG).into())], None);
                    let _ = shaped.paint(point(px(x0), px(origin_y)), px(lh), TextAlign::Left, None, window, cx);
                } else if self.spacing != 0. || self.colors.len() > 1 {
                    // 字间距、逐字上色：一个字一个字摆。
                    for (n, g) in layout.glyphs[k..e].iter().enumerate() {
                        let color = self.colors[colored % self.colors.len()];
                        colored += 1;
                        let s: String = g.ch.to_string();
                        let shaped = ts.shape_line(s.clone().into(), px(self.size), &[run(s.len(), span.kind, self.weight, color)], None);
                        let _ = shaped.paint(point(px(f32::from(bounds.origin.x) + layout.xs[li][k - line.start + n]), px(top)), px(lh), TextAlign::Left, None, window, cx);
                    }
                } else {
                    let shaped = ts.shape_line(piece.to_string().into(), px(self.size), &[run(piece.len(), span.kind, self.weight, self.colors[0])], None);
                    let _ = shaped.paint(point(px(x0), px(top)), px(lh), TextAlign::Left, None, window, cx);
                }
                k = e;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        break_lines, can_break, hit_test_para, logical_line_bounds, selection_line_span, word_bounds,
        Glyph, GlyphMeta,
    };
    use gpui_kit::{point, px};

    /// 造一串字：中文 14 宽，英文和空格 7 宽；`code` 里的字算行内代码（首尾各加 4 的内边距）。
    fn glyphs(text: &str, code: Option<(usize, usize)>) -> Vec<Glyph> {
        let chars: Vec<char> = text.chars().collect();
        chars.iter().enumerate().map(|(i, &ch)| {
            let base = if ch == '\n' { 0. } else if super::is_cjk(ch) { 14. } else { 7. };
            let (span, pad_before, pad_after) = match code {
                Some((a, b)) if i >= a && i < b => (1, if i == a { 4. } else { 0. }, if i + 1 == b { 4. } else { 0. }),
                Some((_, b)) if i >= b => (2, 0., 0.),
                _ => (0, 0., 0.),
            };
            Glyph { ch, span, byte: i, advance: base + pad_before + pad_after, pad_before }
        }).collect()
    }
    fn metas(gs: &[Glyph]) -> Vec<GlyphMeta> {
        gs.iter().map(|g| GlyphMeta { ch: g.ch, advance: g.advance, pad_before: g.pad_before }).collect()
    }
    fn line_xs(gs: &[Glyph], lines: &[super::Line]) -> Vec<Vec<f32>> {
        lines.iter().map(|l| {
            let mut x = 0.;
            gs[l.start..l.end].iter().map(|g| { let at = x + g.pad_before; x += g.advance; at }).collect()
        }).collect()
    }
    fn texts(text: &str, code: Option<(usize, usize)>, width: f32) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        break_lines(&glyphs(text, code), width).iter().map(|l| chars[l.start..l.end].iter().collect::<String>()).collect()
    }

    #[test]
    fn chinese_breaks_anywhere_but_keeps_punctuation_off_line_start() {
        // 70 宽放 5 个中文字；「，」不能在行首，跟着前一个字走。
        assert_eq!(texts("一二三四五，六七", None, 70.), vec!["一二三四", "五，六七"]);
    }

    #[test]
    fn english_breaks_between_words_and_mixed_with_chinese() {
        // 「用 cargo 跑测试」：英文词不拆开，中英之间能断。
        assert_eq!(texts("先用cargo跑测试", None, 60.), vec!["先用", "cargo跑", "测试"]);
        assert_eq!(texts("hello world again", None, 84.), vec!["hello world ", "again"]);
    }

    #[test]
    fn inline_code_wraps_across_lines_with_padding_counted() {
        // 「看 `a b` 吧」：代码里的空格是断点；内边距算进宽度。
        let text = "看看aaa bbb吧";
        let lines = break_lines(&glyphs(text, Some((2, 9))), 60.);
        let chars: Vec<char> = text.chars().collect();
        let got: Vec<String> = lines.iter().map(|l| chars[l.start..l.end].iter().collect()).collect();
        assert_eq!(got, vec!["看看aaa ", "bbb吧"]);
        assert!(lines.iter().all(|l| l.width <= 60.));
    }

    #[test]
    fn overlong_word_is_hard_broken() {
        let lines = texts("abcdefghijkl", None, 35.);
        assert_eq!(lines, vec!["abcde", "fghij", "kl"]);
    }

    #[test]
    fn hyphen_and_newline() {
        assert_eq!(texts("tongxi-gpui", None, 50.), vec!["tongxi-", "gpui"]);
        assert_eq!(texts("一\n二", None, 100.), vec!["一", "二"]);
        assert!(!can_break('（', '一') && !can_break('一', '。'));
    }

    #[test]
    fn hit_test_maps_points_to_glyph_boundaries_across_lines() {
        let gs = glyphs("abc\ndef", None);
        let lines = break_lines(&gs, 100.);
        let xs = line_xs(&gs, &lines);
        let ms = metas(&gs);
        let origin = point(px(10.), px(20.));
        // 第一行：a [0..7), b [7..14), c [14..21)，中点分别为 3.5, 10.5, 17.5
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(11.), px(25.))), 0);
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(15.), px(25.))), 1);
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(29.), px(25.))), 3);
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(90.), px(25.))), 3);
        // 第二行（index 4='d', 5='e', 6='f'）
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(11.), px(45.))), 4);
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(20.), px(45.))), 5);
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(80.), px(45.))), 7);
        // 段落上方 / 下方夹逼
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(50.), px(5.))), 0);
        assert_eq!(hit_test_para(&ms, &lines, &xs, origin, 20., point(px(50.), px(90.))), 7);
    }

    #[test]
    fn word_and_line_bounds_handle_mixed_cjk_and_ascii() {
        let gs = glyphs("用 cargo_test 跑测试\n第二行", None);
        let ms = metas(&gs);
        // "cargo_test" 在索引 2..12
        assert_eq!(word_bounds(&ms, 5), (2, 12));
        // "跑测试" 在索引 13..16
        assert_eq!(word_bounds(&ms, 14), (13, 16));
        // 第一行 0..16，第二行 17..20
        assert_eq!(logical_line_bounds(&ms, 5), (0, 16));
        assert_eq!(logical_line_bounds(&ms, 18), (17, 20));
    }

    #[test]
    fn selection_line_span_covers_inline_code_padding_and_newlines() {
        let gs = glyphs("a`bc`\nd", Some((1, 5)));
        let lines = break_lines(&gs, 200.);
        let xs = line_xs(&gs, &lines);
        // 选中跨两行 0..7：第一行应覆盖整行并加 4px 换行提示，第二行覆盖 'd'（宽 7）
        let s0 = selection_line_span(&gs, &lines[0], &xs[0], 0, 7).unwrap();
        assert_eq!(s0.0, 0.0);
        assert!((s0.1 - (7. + 4. + 7. * 4. + 4. + 4.)).abs() < 0.01);
        let s1 = selection_line_span(&gs, &lines[1], &xs[1], 0, 7).unwrap();
        assert_eq!(s1, (0.0, 7.0));
        // 仅选中第二行时第一行不画
        assert_eq!(selection_line_span(&gs, &lines[0], &xs[0], 6, 7), None);
    }

    #[test]
    fn normalize_newlines_strips_crlf_and_cr() {
        assert_eq!(super::normalize_newlines("a\r\nb\rc\n".into()), "a\nb\nc\n");
        assert_eq!(super::normalize_newlines("plain".into()), "plain");
    }
}
