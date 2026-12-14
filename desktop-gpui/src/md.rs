//! 同席成员输出的小 Markdown（src/agent_markdown.ts 的同款规则）：段内每行硬换行、标题一律 h3、
//! 只认行内代码和 **粗体**；排版数值照 agent_transcript.css + theme.css。公式和本机文件链接没迁（原样显示文字）。

use gpui_kit::{prelude::FluentBuilder as _, *};

#[derive(Clone, Copy, PartialEq)]
enum Span { Plain, Bold, Code }

pub enum Block { Para(Vec<String>), List(bool, Vec<String>), Code(String), Heading(String), Quote(String), Table(Vec<Vec<String>>) }

pub fn parse(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let (mut para, mut list, mut table): (Vec<String>, Option<(bool, Vec<String>)>, Vec<String>) = (Vec::new(), None, Vec::new());
    let mut fence: Option<String> = None;
    let mut code: Vec<String> = Vec::new();
    let flush = |para: &mut Vec<String>, out: &mut Vec<Block>| if !para.is_empty() { out.push(Block::Para(std::mem::take(para))); };
    let close = |list: &mut Option<(bool, Vec<String>)>, out: &mut Vec<Block>| if let Some((o, items)) = list.take() { out.push(Block::List(o, items)); };
    for line in text.split('\n') {
        let trimmed = line.trim_start();
        if fence.is_none() && line.trim().starts_with('|') && line.trim().ends_with('|') && line.trim().len() > 1 {
            if table.is_empty() { flush(&mut para, &mut out); close(&mut list, &mut out); }
            table.push(line.to_string());
            continue;
        }
        flush_table(&mut table, &mut para, &mut out);
        let marker = { let t = trimmed; let n = t.chars().take_while(|c| *c == '`').count().max(t.chars().take_while(|c| *c == '~').count()); (n >= 3).then(|| t[..n].to_string()) };
        if let Some(f) = &fence {
            if marker.as_ref().is_some_and(|m| m.as_bytes()[0] == f.as_bytes()[0] && m.len() >= f.len()) { out.push(Block::Code(code.join("\n"))); code.clear(); fence = None; } else { code.push(line.to_string()); }
            continue;
        }
        if let Some(m) = marker { flush(&mut para, &mut out); close(&mut list, &mut out); fence = Some(m); continue; }
        if let Some((ordered, item)) = list_item(trimmed) {
            flush(&mut para, &mut out);
            if list.as_ref().is_some_and(|(o, _)| *o != ordered) { close(&mut list, &mut out); }
            list.get_or_insert((ordered, Vec::new())).1.push(item.to_string());
            continue;
        }
        close(&mut list, &mut out);
        if line.trim().is_empty() { flush(&mut para, &mut out); continue; }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(char::is_whitespace) && trimmed == line { flush(&mut para, &mut out); out.push(Block::Heading(trimmed[hashes..].trim().to_string())); continue; }
        if let Some(q) = line.strip_prefix('>') { flush(&mut para, &mut out); out.push(Block::Quote(q.strip_prefix(' ').unwrap_or(q).to_string())); continue; }
        para.push(line.to_string());
    }
    flush_table(&mut table, &mut para, &mut out);
    flush(&mut para, &mut out);
    close(&mut list, &mut out);
    if fence.is_some() { out.push(Block::Code(code.join("\n"))); }
    out
}

/// 连续几行 `| … |`：第二行是 `|---|` 分隔行才排成表格，否则照普通段落。
fn flush_table(table: &mut Vec<String>, para: &mut Vec<String>, out: &mut Vec<Block>) {
    if table.is_empty() { return; }
    let rows = std::mem::take(table);
    let is_sep = |l: &str| { let t = l.trim().trim_matches('|'); !t.is_empty() && t.split('|').all(|c| { let c = c.trim().trim_matches(':'); c.len() >= 2 && c.chars().all(|x| x == '-') }) };
    if rows.len() >= 2 && is_sep(&rows[1]) {
        let cells = |r: &str| r.trim().trim_start_matches('|').trim_end_matches('|').split('|').map(|c| c.trim().to_string()).collect::<Vec<_>>();
        out.push(Block::Table(std::iter::once(&rows[0]).chain(&rows[2..]).map(|r| cells(r)).collect()));
    } else { para.extend(rows); }
}

/// `- x`、`* x`、`+ x`、`1. x`、`1) x`
fn list_item(t: &str) -> Option<(bool, &str)> {
    let mut chars = t.char_indices();
    let (_, c) = chars.next()?;
    if matches!(c, '-' | '*' | '+') { return t[1..].strip_prefix(|c: char| c.is_whitespace()).map(|r| (false, r.trim_start())).filter(|(_, r)| !r.is_empty()); }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 { return None; }
    let rest = &t[digits..];
    let rest = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'))?;
    rest.strip_prefix(|c: char| c.is_whitespace()).map(|r| (true, r.trim_start())).filter(|(_, r)| !r.is_empty())
}

/// 行内：反引号里是代码，其余里 **…** 是粗体（agent_markdown.ts 的 inline/bold）。
fn spans(line: &str) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(a) = rest.find('`') {
        let Some(b) = rest[a + 1..].find('`') else { break };
        bold(&rest[..a], &mut out);
        out.push((rest[a + 1..a + 1 + b].to_string(), Span::Code));
        rest = &rest[a + 2 + b..];
    }
    bold(rest, &mut out);
    out
}
fn bold(text: &str, out: &mut Vec<(String, Span)>) {
    let mut rest = text;
    while let Some(a) = rest.find("**") {
        let Some(b) = rest[a + 2..].find("**").filter(|b| *b > 0 && !rest[a + 2..a + 2 + b].contains('\n')) else { break };
        if a > 0 { out.push((rest[..a].to_string(), Span::Plain)); }
        out.push((rest[a + 2..a + 2 + b].to_string(), Span::Bold));
        rest = &rest[a + 4 + b..];
    }
    if !rest.is_empty() { out.push((rest.to_string(), Span::Plain)); }
}

pub const SANS: &str = "Noto Sans SC";
pub const MONO: &str = "Cascadia Code";

/// 几行行内文字拼成一段 StyledText，行间硬换行。
// shortcut: GPUI 的一段文字里不能单独改字号和内边距，行内代码只能同字号、换等宽字体加底色（网页是 .9em、1px 4px 内边距、4px 圆角）。
fn rich(lines: &[String], color: Hsla) -> StyledText {
    let mut text = String::new();
    let mut runs = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 { text.push('\n'); runs.push(run(1, Span::Plain, color)); }
        for (piece, kind) in spans(line) {
            if piece.is_empty() { continue; }
            text.push_str(&piece);
            runs.push(run(piece.len(), kind, color));
        }
    }
    StyledText::new(text).with_runs(runs)
}
fn run(len: usize, kind: Span, color: Hsla) -> TextRun {
    let mut f = font(if kind == Span::Code { MONO } else { SANS });
    if kind == Span::Bold { f.weight = FontWeight::BOLD; }
    TextRun {
        len, font: f,
        color: if kind == Span::Code { rgb(0x57677b).into() } else { color },
        background_color: (kind == Span::Code).then(|| rgba(0xf6f5fcd9).into()),
        underline: None, strikethrough: None,
    }
}

/// 排一段正文。size/line：成员回复 15px / 28.5px；发给成员的（派活、交回）14px / 25.9px。列表、代码块各自固定。
pub fn render(blocks: &[Block], id: u64, size: f32, line: f32, color: Hsla) -> Div {
    let n = blocks.len();
    div().flex().flex_col().w_full().children(blocks.iter().enumerate().map(|(i, b)| {
        let (first, last) = (i == 0, i + 1 == n);
        // 首尾块不要外边距（网页里 :first-child / :last-child 也是 0）。
        let m = |d: Div, top: f32, bottom: f32| d.mt(px(if first { 0. } else { top })).mb(px(if last { 0. } else { bottom }));
        match b {
            Block::Para(lines) => m(div().text_size(px(size)).line_height(px(line)).child(rich(lines, color)), 0., 14.).into_any_element(),
            Block::Heading(t) => m(div().text_size(px(16.)).line_height(px(29.6)).font_weight(FontWeight::SEMIBOLD).child(rich(std::slice::from_ref(t), color)), 20., 10.).into_any_element(),
            Block::Quote(t) => m(div().pl(px(14.)).border_l_2().border_color(rgb(0xe0e5ed)).text_size(px(size)).line_height(px(line)).child(rich(std::slice::from_ref(t), rgb(0x8390a1).into())), 10., 10.).into_any_element(),
            Block::Code(code) => m(div().child(div().id(("pre", id * 1000 + i as u64)).overflow_x_scroll().px(px(15.)).py(px(13.)).rounded(px(7.)).bg(rgba(0xf6f5fcd9))
                .font_family(MONO).text_size(px(13.)).line_height(px(22.1)).text_color(rgb(0x57677b)).whitespace_nowrap()
                .child(code.clone())), 12., 12.).into_any_element(),
            Block::List(ordered, items) => m(div().flex().flex_col().text_size(px(14.)).line_height(px(25.9)).children(items.iter().enumerate().map(|(k, item)| {
                let marker = if *ordered { format!("{}.", k + 1) } else { "•".into() };
                div().flex().my(px(4.)).child(div().w(px(22.)).flex_none().flex().justify_end().pr(px(6.)).child(marker)).child(div().flex_1().min_w_0().child(rich(std::slice::from_ref(item), color)))
            })), 10., 16.).into_any_element(),
            Block::Table(rows) => m(div().flex().flex_col().text_size(px(13.)).line_height(px(22.)).border_1().border_color(rgba(0x767eac26)).rounded(px(8.)).children(rows.iter().enumerate().map(|(r, cells)| {
                div().flex().when(r == 0, |d| d.font_weight(FontWeight::SEMIBOLD).bg(rgba(0xffffff66))).when(r > 0, |d| d.border_t_1().border_color(rgba(0x767eac1f)))
                    .children(cells.iter().map(|c| div().flex_1().min_w_0().px(px(10.)).py(px(6.)).child(rich(std::slice::from_ref(c), color))))
            })), 10., 14.).into_any_element(),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::{parse, spans, Block, Span}; // 不能 use super::*：gpui 的 test 宏会盖掉标准 #[test]
    #[test]
    fn parses_like_agent_markdown() {
        let b = parse("第一行\n第二行\n\n1. 甲\n2. 乙\n- 丙\n```rs\nfn x() {}\n```\n## 标题\n> 引用");
        assert!(matches!(&b[0], Block::Para(l) if l.len() == 2));
        assert!(matches!(&b[1], Block::List(true, i) if i.len() == 2));
        assert!(matches!(&b[2], Block::List(false, i) if i.len() == 1));
        assert!(matches!(&b[3], Block::Code(c) if c == "fn x() {}"));
        assert!(matches!(&b[4], Block::Heading(h) if h == "标题"));
        assert!(matches!(&b[5], Block::Quote(q) if q == "引用"));
    }
    #[test]
    fn inline_code_and_bold() {
        let s = spans("用 `cargo` 跑 **测试** 完");
        assert_eq!(s.iter().map(|(t, k)| (t.as_str(), *k == Span::Code, *k == Span::Bold)).collect::<Vec<_>>(),
            vec![("用 ", false, false), ("cargo", true, false), (" 跑 ", false, false), ("测试", false, true), (" 完", false, false)]);
    }
    #[test]
    fn table_needs_separator() {
        assert!(matches!(&parse("| a | b |\n|---|---|\n| 1 | 2 |")[0], Block::Table(r) if r.len() == 2));
        assert!(matches!(&parse("| a | b |\n| 1 | 2 |")[0], Block::Para(_)));
    }
}
