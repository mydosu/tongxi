//! 段落文字元素：网页里 <p> 加行内 <code>、<strong> 那样排一段字。GPUI 自带的文字一段只能一个字号、run 上也加不了内边距和圆角，
//! 所以这里自己来：各 run 分别 shape（行内代码用小一号的等宽字体），按字取宽度，自己折行（中文按字、英文按词、标点避头尾、
//! 超长的词按字硬断——同 overflow-wrap: anywhere），行内代码先画圆角底再画字，字间距逐字加。
//! 每一行每个字的位置留在 Layout 里，以后做选中复制时拿来做命中测试。

use std::{cell::RefCell, rc::Rc};

use gpui_kit::*;

use crate::ui::{MONO, SANS};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Plain, Bold, Code }

#[derive(Clone, Debug)]
pub struct Span { pub text: String, pub kind: Kind }

/// 行内代码（agent_transcript.css .agent-turn-text code + theme.css）：.9em 等宽、左右 4px 内边距、上下 1px、4px 圆角、淡紫白底、#57677b。
const CODE_PAD_X: f32 = 4.0;
const CODE_PAD_Y: f32 = 1.0;
const CODE_RADIUS: f32 = 4.0;
const CODE_BG: u32 = 0xf6f5fcd9;
const CODE_FG: u32 = 0x57677bff;

pub struct Paragraph {
    spans: Rc<Vec<Span>>,
    size: f32,
    line_height: f32,
    spacing: f32,
    weight: FontWeight,
    /// 一种颜色就全段同色；多种就逐字轮流取（「同席」两字各取渐变上的一段）。
    colors: Rc<Vec<Hsla>>,
    /// 块级（占满可用宽度、折行）还是行内标签（按内容宽、不折行）。
    block: bool,
    /// 行内代码的底：成员回复里 0xf6f5fcd9，聊天气泡里 rgb(246 246 252 / .62)（theme.css 的 .bubble.markdown code）。
    code_bg: u32,
}

impl Paragraph {
    /// 一段正文：占满可用宽度、折行。
    pub fn new(spans: Vec<Span>, size: f32, line_height: f32, color: Hsla) -> Self {
        Self { spans: Rc::new(spans), size, line_height, spacing: 0., weight: FontWeight::NORMAL, colors: Rc::new(vec![color]), block: true, code_bg: CODE_BG }
    }
    pub fn weight(mut self, weight: FontWeight) -> Self { self.weight = weight; self }
    pub fn code_bg(mut self, rgba: u32) -> Self { self.code_bg = rgba; self }
    /// 行内的一小块（按内容宽、不折行）：本机文件链接要和文字同行时，文字切成小块摆进 flex-wrap 里。
    pub fn inline(spans: Vec<Span>, size: f32, line_height: f32, color: Hsla) -> Self { let mut p = Self::new(spans, size, line_height, color); p.block = false; p }
    /// 带字间距的短标签（侧栏「AGENT HUB」「最近会话」、品牌字）：按内容宽，不折行。
    pub fn letters(text: &str, size: f32, line_height: f32, spacing: f32, weight: FontWeight, colors: Vec<Hsla>) -> Self {
        Self { spans: Rc::new(vec![Span { text: text.into(), kind: Kind::Plain }]), size, line_height, spacing, weight, colors: Rc::new(colors), block: false, code_bg: CODE_BG }
    }
}

/// 折行用的一个字：属于哪个 span、在 span 文本里的字节位置、占多宽（含字间距和行内代码的内边距）。
#[derive(Clone, Copy, Debug)]
pub struct Glyph { pub ch: char, pub span: usize, pub byte: usize, pub advance: f32, pub pad_before: f32 }

#[derive(Clone, Debug, PartialEq)]
pub struct Line { pub start: usize, pub end: usize, pub width: f32 }

/// 排好的一段：所有字、各行范围；每行每个字左边缘的 x（以后选中复制做命中测试用）。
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
    let mut f = font(if kind == Kind::Code { MONO } else { SANS });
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
        let lines = match (self.block, width) { (true, Some(w)) => break_lines(&glyphs, w), _ => break_lines(&glyphs, f32::INFINITY) };
        let xs = lines.iter().map(|l| {
            let mut x = 0.;
            glyphs[l.start..l.end].iter().map(|g| { let at = x + g.pad_before; x += g.advance; at }).collect()
        }).collect();
        let natural = lines.iter().map(|l| l.width).fold(0., f32::max);
        Layout { width: if self.block { width.unwrap_or(natural) } else { natural }, glyphs, lines, xs }
    }
}

type Shared = Rc<RefCell<Option<(f32, Layout)>>>;

impl Element for Paragraph {
    type RequestLayoutState = Shared;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, Shared) {
        let shared: Shared = Rc::new(RefCell::new(None));
        let mut style = Style::default();
        if self.block { style.size.width = relative(1.).into(); }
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

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut Shared, window: &mut Window, _: &mut App) {
        let w = f32::from(bounds.size.width);
        let stale = state.borrow().as_ref().map_or(true, |(width, _)| self.block && (width - w).abs() > 0.5);
        if stale { *state.borrow_mut() = Some((w, self.layout(Some(w), window))); }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut Shared, _: &mut (), window: &mut Window, cx: &mut App) {
        let state = state.borrow();
        let Some((_, layout)) = state.as_ref() else { return };
        let lh = self.line_height;
        let ts = window.text_system().clone();
        let metrics = |kind: Kind| {
            let id = ts.resolve_font(&font_for(kind, self.weight));
            let size = px(self.span_size(kind));
            (f32::from(ts.ascent(id, size)), f32::from(ts.descent(id, size)))
        };
        let (asc, desc) = metrics(Kind::Plain);
        let (code_asc, code_desc) = metrics(Kind::Code);
        // 同一行里正文和小一号的代码按基线对齐：先按正文字体算出这一行的基线。
        let baseline_in_line = (lh - (asc + desc)) / 2. + asc;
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
                let width: f32 = layout.glyphs[k..e].iter().map(|g| g.advance).sum::<f32>() - layout.glyphs[k].pad_before;
                let text_end = layout.glyphs.get(e).filter(|g| g.span == span_ix).map_or(span.text.len(), |g| g.byte);
                let piece = &span.text[layout.glyphs[k].byte..text_end];
                let piece = piece.trim_end_matches('\n');
                if span.kind == Kind::Code {
                    // 行内代码的底：从片段起点往左让出内边距（只有代码开头那一片有），往右到片段宽；高是等宽字体的内容区 + 上下 1px。
                    let left = x0 - layout.glyphs[k].pad_before;
                    let right = x0 + width;
                    let bg_top = baseline - code_asc - CODE_PAD_Y;
                    let bg = Bounds::new(point(px(left), px(bg_top)), size(px(right - left), px(code_asc + code_desc + CODE_PAD_Y * 2.)));
                    window.paint_quad(fill(bg, rgba(self.code_bg)).corner_radii(px(CODE_RADIUS)));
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
    use super::{break_lines, can_break, Glyph};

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
}
