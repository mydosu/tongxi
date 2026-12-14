//! 同席成员输出的小 Markdown（src/agent_markdown.ts 的同款规则）：段内每行硬换行、标题一律 h3、
//! 只认行内代码和 **粗体**；排版数值照 agent_transcript.css + styles.css（气泡）+ theme.css，块间距按网页 margin 折叠取大值。
//! 本机图片 `![说明](绝对路径)` 画成预览、`[文件名](绝对路径)` 画成可定位的文件钮；公式另立一步（原样显示文字）。

use std::{cell::RefCell, collections::HashMap, ops::Range, path::{Path, PathBuf}, sync::Arc};

use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::json;

use crate::{text::{Kind, Paragraph, Span as TextSpan}, transport::invoke, ui::{self, MONO}, Hub};

#[derive(Clone, Copy, PartialEq)]
enum Span { Plain, Bold, Code }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align { Left, Center, Right }

pub enum Block { Para(Vec<String>), List(bool, Vec<String>), Code(String), Heading(String), Quote(String), Table(Vec<Vec<String>>, Vec<Align>) }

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
        // agent_markdown.ts：冒号结尾才对齐（两头冒号居中、只有结尾冒号靠右），其余靠左。
        let align = cells(&rows[1]).iter().map(|c| if c.ends_with(':') { if c.starts_with(':') { Align::Center } else { Align::Right } } else { Align::Left }).collect();
        out.push(Block::Table(std::iter::once(&rows[0]).chain(&rows[2..]).map(|r| cells(r)).collect(), align));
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

/// 几行行内文字拼成一段（行间硬换行），交给自写的段落元素排：行内代码小一号、带内边距和圆角底。
fn rich(lines: &[String], size: f32, line_height: f32, color: Hsla) -> Paragraph {
    let mut out: Vec<TextSpan> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 { out.push(TextSpan { text: "\n".into(), kind: Kind::Plain }); }
        for (piece, kind) in spans(line) {
            if piece.is_empty() { continue; }
            out.push(TextSpan { text: piece, kind: match kind { Span::Plain => Kind::Plain, Span::Bold => Kind::Bold, Span::Code => Kind::Code } });
        }
    }
    Paragraph::new(out, size, line_height, color)
}


// ---------------- 本机图片 / 文件链接（agent_markdown.ts 的 LOCAL_LINK） ----------------

#[derive(Clone, Debug, PartialEq)]
pub struct Link { pub range: Range<usize>, pub image: bool, pub label: String, pub path: String }

fn is_local_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || p.starts_with("\\\\") || p.starts_with("file:///")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 3; continue; }
        }
        out.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 正文里的 `![说明](本机绝对路径)`（图片）和 `[文件名](本机绝对路径)`（文件）；路径可以包在 `<>` 里，`file:///` 会解码。
pub fn local_links(text: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find('[') {
        let open = from + rel;
        let tail = &text[open + 1..];
        let Some(close) = tail.find([']', '\n']).filter(|i| tail.as_bytes()[*i] == b']') else { from = open + 1; continue };
        let label = &tail[..close];
        let after = &tail[close + 1..];
        let Some(after) = after.strip_prefix('(') else { from = open + 1; continue };
        let after = after.strip_prefix('<').unwrap_or(after);
        let len = after.find(['<', '>', '(', ')', '\n']).unwrap_or(after.len());
        let (path, rest) = (&after[..len], &after[len..]);
        let rest = rest.strip_prefix('>').unwrap_or(rest);
        if len == 0 || !rest.starts_with(')') || !is_local_path(path.trim()) { from = open + 1; continue; }
        let mut path = path.trim().to_string();
        if let Some(p) = path.strip_prefix("file:///") { path = percent_decode(p); }
        let end = text.len() - rest.len() + 1;
        let image = open > 0 && text.as_bytes()[open - 1] == b'!';
        let label = label.trim();
        let label = if label.is_empty() { path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string() } else { label.to_string() };
        out.push(Link { range: (if image { open - 1 } else { open })..end, image, label, path });
        from = end;
    }
    out
}

/// 一行里的片段：普通文字（含行内代码，原样交给 rich 去排）或本机链接。反引号里的链接不算。
enum Seg { Text(String), Link(Link) }

fn line_segs(line: &str) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    let push_text = |t: &str, out: &mut Vec<Seg>| if !t.is_empty() { match out.last_mut() { Some(Seg::Text(p)) => p.push_str(t), _ => out.push(Seg::Text(t.to_string())) } };
    let mut rest = line;
    loop {
        let code = rest.find('`').and_then(|a| rest[a + 1..].find('`').map(|b| (a, b)));
        let plain = &rest[..code.map_or(rest.len(), |(a, _)| a)];
        let mut last = 0;
        for l in local_links(plain) {
            push_text(&plain[last..l.range.start], &mut out);
            last = l.range.end;
            out.push(Seg::Link(l));
        }
        push_text(&plain[last..], &mut out);
        let Some((a, b)) = code else { break };
        push_text(&rest[a..a + b + 2], &mut out);
        rest = &rest[a + b + 2..];
    }
    out
}

/// 手机 / 本机都不在这里打开资源管理器之外的东西：点击只调 reveal_file，由后端定位。
pub fn reveal(path: String, cx: &mut App) {
    let task = invoke::<serde_json::Value>(cx, "reveal_file", json!({ "path": path }));
    cx.spawn(async move |_| { let _ = task.await; }).detach();
}

#[derive(Clone)]
enum Preview { Loading, Ready(Arc<RenderImage>, f32, f32), Missing }

thread_local! { static PREVIEWS: RefCell<HashMap<PathBuf, Preview>> = RefCell::new(HashMap::new()); }

/// .md-image：最宽 520、最高 420，解码在后台，好了通知页面重排。
fn preview(path: &Path, hub: &WeakEntity<Hub>, cx: &mut App) -> Preview {
    if let Some(p) = PREVIEWS.with(|m| m.borrow().get(path).cloned()) { return p; }
    PREVIEWS.with(|m| m.borrow_mut().insert(path.to_path_buf(), Preview::Loading));
    let (file, hub) = (path.to_path_buf(), hub.clone());
    cx.spawn(async move |cx| {
        let f = file.clone();
        let done = cx.background_executor().spawn(async move {
            let img = image::open(&f).ok()?;
            let (ow, oh) = (img.width() as f32, img.height() as f32);
            let scale = (520. / ow).min(420. / oh).min(1.);
            let (dw, dh) = ((ow * scale).max(1.).round(), (oh * scale).max(1.).round());
            let img = if ow > dw * 2. { img.thumbnail((dw * 2.) as u32, (dh * 2.) as u32) } else { img };
            Some((ui::render_image(img.to_rgba8()), dw, dh))
        }).await;
        PREVIEWS.with(|m| m.borrow_mut().insert(file, match done { Some((i, w, h)) => Preview::Ready(i, w, h), None => Preview::Missing }));
        let _ = hub.update(cx, |this, cx| {
            let n = this.scroller.read(cx).item_count();
            this.scroller.update(cx, |s, cx| s.remeasure_items(0..n, cx));
            cx.notify();
        });
    }).detach();
    Preview::Loading
}

fn link_element(l: &Link, id: u64, ix: usize, hub: &WeakEntity<Hub>, cx: &mut App) -> AnyElement {
    let eid = SharedString::from(format!("md-link-{id}-{ix}"));
    let path = l.path.clone();
    let click = move |_: &ClickEvent, _: &mut Window, cx: &mut App| reveal(path.clone(), cx);
    if !l.image {
        return div().id(eid).flex().items_center().gap(px(6.)).max_w_full().my(px(2.)).px(px(10.)).py(px(3.)).border_1().border_color(rgba(0xcdcde4cc)).rounded(px(8.))
            .bg(rgba(0xffffff99)).cursor_pointer().hover(|d| d.border_color(rgb(0x8a7cff))).on_click(click)
            .child(div().flex_none().child("▤")).child(div().min_w_0().truncate().child(l.label.clone())).into_any_element();
    }
    match preview(Path::new(&l.path), hub, cx) {
        Preview::Ready(image, w, h) => div().id(eid).my(px(6.)).cursor_pointer().on_click(click)
            .child(img(image).w(px(w)).h(px(h)).rounded(px(10.)).object_fit(ObjectFit::Contain)).into_any_element(),
        Preview::Loading => div().id(eid).my(px(6.)).w(px(120.)).h(px(60.)).rounded(px(10.)).bg(rgba(0x0000000d)).into_any_element(),
        Preview::Missing => div().id(eid).my(px(6.)).text_color(rgb(0x9a6b6b)).text_size(px(12.)).cursor_pointer().on_click(click)
            .child(format!("图片无法显示：{}", l.label)).into_any_element(),
    }
}

// ---------------- 排版数值与块间距折叠 ----------------

/// 一套排版数值：成员回复（.agent-turn-text）和聊天气泡（.bubble.markdown）各一套。
#[derive(Clone, Copy)]
pub struct Style {
    pub bubble: bool,
    pub p_mb: f32,
    pub h_size: f32, pub h_line: f32, pub h_mt: f32, pub h_mb: f32,
    pub list_mt: f32, pub list_mb: f32, pub li_my: f32,
    pub quote_m: f32, pub quote_color: u32,
    pub pre_m: f32, pub pre_px: f32, pub pre_py: f32, pub pre_bg: u32, pub pre_font: f32, pub pre_line: f32,
    pub table_mt: f32, pub table_mb: f32,
    pub code_bg: u32,
}

impl Style {
    /// agent_transcript.css 的 .agent-turn-text。
    pub const MEMBER: Style = Style {
        bubble: false, p_mb: 14., h_size: 16., h_line: 29.6, h_mt: 20., h_mb: 10., list_mt: 10., list_mb: 16., li_my: 4., quote_m: 10., quote_color: 0x8390a1,
        pre_m: 12., pre_px: 15., pre_py: 13., pre_bg: 0xf6f5fcd9, pre_font: 11.7, pre_line: 22.1, table_mt: 10., table_mb: 14., code_bg: 0xf6f5fcd9,
    };
    /// styles.css 的 .bubble.markdown（theme.css：代码底 rgb(246 246 252 / .62)；pre 12.5px、code .9em）。
    pub const BUBBLE: Style = Style {
        bubble: true, p_mb: 10., h_size: 15., h_line: 26.25, h_mt: 14., h_mb: 8., list_mt: 6., list_mb: 10., li_my: 2., quote_m: 6., quote_color: 0x6b7582,
        pre_m: 8., pre_px: 13., pre_py: 11., pre_bg: 0xf6f6fc9e, pre_font: 11.25, pre_line: 21.25, table_mt: 6., table_mb: 10., code_bg: 0xf6f6fc9e,
    };
    pub fn with_p(mut self, mb: f32) -> Self { self.p_mb = mb; self }
    fn margins(&self, b: &Block) -> (f32, f32) {
        match b {
            Block::Para(_) => (0., self.p_mb),
            Block::Heading(_) => (self.h_mt, self.h_mb),
            Block::Quote(_) => (self.quote_m, self.quote_m),
            Block::Code(_) => (self.pre_m, self.pre_m),
            Block::List(..) => (self.list_mt, self.list_mb),
            Block::Table(..) => (self.table_mt, self.table_mb),
        }
    }
}

/// 每块的（上外边距，下外边距）：相邻块取 max(上一块的下边距, 这一块的上边距)（网页 margin 折叠）；
/// 成员回复里首块的上边距和消息头的 10px 下边距折叠掉、只有段落的末尾下边距清零（`p:last-child`）；
/// 气泡里 `> :last-child` 一律清零，首块的上边距照留（气泡自己有内边距，不折叠）。
pub fn spacing(blocks: &[Block], style: &Style) -> Vec<(f32, f32)> {
    let n = blocks.len();
    (0..n).map(|i| {
        let (mt, mb) = style.margins(&blocks[i]);
        let top = if i == 0 { if style.bubble { mt } else { 0. } } else { style.margins(&blocks[i - 1]).1.max(mt) };
        let bottom = if i + 1 < n { 0. } else if style.bubble || matches!(blocks[i], Block::Para(_)) { 0. } else { mb };
        (top, bottom)
    }).collect()
}

/// 一个字的显示宽度（中日文 1em、其他约 .55em），表格按内容定列宽用。
fn text_em(s: &str) -> f32 { s.chars().map(|c| if c as u32 > 0x2e80 { 1. } else { 0.55 }).sum() }

pub fn table_col_widths(rows: &[Vec<String>], font: f32) -> Vec<f32> {
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    (0..cols).map(|c| {
        let w = rows.iter().enumerate().filter_map(|(r, row)| row.get(c).map(|t| (r, t)))
            .map(|(r, t)| text_em(t) * font * if r == 0 { 1.08 } else { 1. }).fold(0f32, f32::max);
        (w + 24.).max(4. * font + 24.)
    }).collect()
}

/// 本机链接要用到的上下文（点图片 / 文件钮、预览加载完通知页面）。
pub struct Links<'a> { pub hub: WeakEntity<Hub>, pub cx: &'a mut App }

/// 排一段正文（成员回复数值）。size/line：成员回复 15px / 28.5px；发给成员的（派活、交回）14px / 25.9px。
pub fn render(blocks: &[Block], id: u64, size: f32, line: f32, color: Hsla) -> Div {
    render_styled(blocks, id, size, line, color, Style::MEMBER, None)
}

/// 文字按能断行的位置切成小块（中日文按字、英文按词、标点避头尾），拼回来等于原文。
pub fn flow_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if prev.is_some_and(|p| crate::text::can_break(p, c)) { out.push(std::mem::take(&mut cur)); }
        cur.push(c);
        prev = Some(c);
    }
    if !cur.is_empty() { out.push(cur); }
    out
}

/// 几行拼成一段；有本机链接的行按网页那样同行排：文字切成小块、文件钮夹在中间，一起 flex-wrap；图片独占一行。
fn inline_lines(lines: &[String], size: f32, line: f32, color: Hsla, style: &Style, id: u64, links: Option<&mut Links>) -> AnyElement {
    let rich_of = |ls: &[String]| rich(ls, size, line, color).code_bg(style.code_bg);
    let Some(links) = links.filter(|_| lines.iter().any(|l| l.contains("](") && !local_links(l).is_empty())) else { return rich_of(lines).into_any_element() };
    let mut col = div().flex().flex_col().w_full();
    for (li, l) in lines.iter().enumerate() {
        if local_links(l).is_empty() { col = col.child(rich_of(std::slice::from_ref(l))); continue; }
        let mut row = div().flex().flex_wrap().items_center().w_full();
        for (si, seg) in line_segs(l).into_iter().enumerate() {
            let ix = li * 64 + si;
            match seg {
                Seg::Text(t) => for (pi, (piece, kind)) in spans(&t).into_iter().enumerate() {
                    let kind = match kind { Span::Plain => Kind::Plain, Span::Bold => Kind::Bold, Span::Code => Kind::Code };
                    for tok in flow_tokens(&piece) {
                        let gap = if tok.ends_with(' ') { size * 0.28 } else { 0. };
                        let p = Paragraph::inline(vec![TextSpan { text: tok, kind }], size, line, color).code_bg(style.code_bg);
                        row = row.child(div().mr(px(gap)).child(p));
                    }
                    let _ = pi;
                },
                Seg::Link(k) if k.image => row = row.child(div().w_full().child(link_element(&k, id, ix, &links.hub, links.cx))),
                Seg::Link(k) => row = row.child(link_element(&k, id, ix, &links.hub, links.cx)),
            }
        }
        col = col.child(row);
    }
    col.into_any_element()
}

pub fn render_styled(blocks: &[Block], id: u64, size: f32, line: f32, color: Hsla, style: Style, mut links: Option<&mut Links>) -> Div {
    let gaps = spacing(blocks, &style);
    let mut out = div().flex().flex_col().w_full();
    for (i, b) in blocks.iter().enumerate() {
        let (top, bottom) = gaps[i];
        let m = |d: Div| d.mt(px(top)).mb(px(bottom));
        out = out.child(match b {
            Block::Para(lines) => m(div().child(inline_lines(lines, size, line, color, &style, id, links.as_deref_mut()))).into_any_element(),
            Block::Heading(t) => m(div().child(rich(std::slice::from_ref(t), style.h_size, style.h_line, color).code_bg(style.code_bg).weight(FontWeight::SEMIBOLD))).into_any_element(),
            // 第二轮扁平（theme.css）：引用块去左线，圆角 8、淡白底、内边距 8/14。
            Block::Quote(t) => m(div().px(px(14.)).py(px(8.)).rounded(px(8.)).bg(rgba(0xffffff59))
                .child(rich(std::slice::from_ref(t), size, line, rgb(style.quote_color).into()).code_bg(style.code_bg))).into_any_element(),
            Block::Code(code) => m(div().child(div().id(("pre", id.wrapping_mul(1000).wrapping_add(i as u64))).overflow_x_scroll().px(px(style.pre_px)).py(px(style.pre_py)).rounded(px(7.)).bg(rgba(style.pre_bg))
                // pre 的字号 × .9 是里面 code 的字号，行高仍是 pre 自己的（成员 13px×1.7，气泡 12.5px×1.7）。
                .font_family(MONO).text_size(px(style.pre_font)).line_height(px(style.pre_line)).text_color(rgb(0x57677b)).whitespace_nowrap()
                .child(code.clone()))).into_any_element(),
            Block::List(ordered, items) => {
                let (ls, ll) = if style.bubble { (size, line) } else { (14., 25.9) };
                let mut list = div().flex().flex_col().text_size(px(ls)).line_height(px(ll));
                for (k, item) in items.iter().enumerate() {
                    let marker = if *ordered { format!("{}.", k + 1) } else { "•".into() };
                    list = list.child(div().flex().my(px(style.li_my)).child(div().w(px(22.)).flex_none().flex().justify_end().pr(px(6.)).child(marker))
                        .child(div().flex_1().min_w_0().child(inline_lines(std::slice::from_ref(item), ls, ll, color, &style, id.wrapping_add(k as u64 + 1), links.as_deref_mut()))));
                }
                m(list).into_any_element()
            }
            Block::Table(rows, align) => {
                let font = if style.bubble { size * 0.92 } else { 13. };
                let lh = if style.bubble { font * 1.6 } else { 22. };
                let widths = table_col_widths(rows, font);
                let last = rows.len() - 1;
                let mut body = div().min_w_full().flex().flex_col().text_size(px(font)).line_height(px(lh));
                for (r, cells) in rows.iter().enumerate() {
                    let mut tr = div().flex().when(r == 0, |d| d.font_weight(FontWeight::SEMIBOLD).bg(rgba(0xf0eefacc)).text_color(rgb(0x4d567c)))
                        .when(r > 0 && r % 2 == 0, |d| d.bg(rgba(0xf6f5fc80))).when(r != last, |d| d.border_b_1().border_color(rgba(0xcdcde480)));
                    for (c, w) in widths.iter().enumerate() {
                        let mut cell = div().flex_basis(px(*w)).flex_shrink_0().px(px(12.)).py(px(6.))
                            .when(align.get(c) == Some(&Align::Center), |d| d.flex().justify_center())
                            .when(align.get(c) == Some(&Align::Right), |d| d.flex().justify_end());
                        cell.style().flex_grow = Some(*w);
                        let text = cells.get(c).cloned().unwrap_or_default();
                        // 单元格里的本机链接也认（和正文一样）。
                        tr = tr.child(cell.child(inline_lines(&[text], font, lh, color, &style, id.wrapping_add((r * 16 + c) as u64 + 1000), links.as_deref_mut())));
                    }
                    body = body.child(tr);
                }
                m(div().child(div().id(("table", id.wrapping_mul(1000).wrapping_add(i as u64))).max_w_full().overflow_x_scroll().rounded(px(10.)).border_1().border_color(rgba(0xcdcde4b2)).bg(rgba(0xffffff8c))
                    .child(body))).into_any_element()
            }
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{local_links, parse, spacing, spans, table_col_widths, Align, Block, Span, Style}; // 不能 use super::*：gpui 的 test 宏会盖掉标准 #[test]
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
        assert!(matches!(&parse("| a | b |\n|---|---|\n| 1 | 2 |")[0], Block::Table(r, _) if r.len() == 2));
        assert!(matches!(&parse("| a | b |\n| 1 | 2 |")[0], Block::Para(_)));
    }

    #[test]
    fn block_margins_collapse_to_the_larger_one() {
        // 段落（下 14）接代码块（上 12）：网页里是 14，不是相加的 26。
        let b = parse("段落\n\n```\ncode\n```\n\n后面");
        let g = spacing(&b, &Style::MEMBER);
        assert_eq!(g[1].0, 14.);
        assert_eq!(g[2].0, 12.); // 代码块下 12 vs 段落上 0
        assert_eq!(g[0].0, 0.);  // 成员回复首块不留上边距
        assert_eq!(g[2].1, 0.);  // 末尾段落下边距清零
        // 气泡：段落（下 10）接代码块（上 8）= 10；首块上边距保留；末块一律清零。
        let g = spacing(&parse("```\ncode\n```\n段落\n\n```\nb\n```"), &Style::BUBBLE);
        assert_eq!((g[0].0, g[1].0, g[2].0, g[2].1), (8., 8., 10., 0.));
        // 末尾是代码块时成员回复保留它的下边距。
        assert_eq!(spacing(&parse("```\nx\n```"), &Style::MEMBER)[0].1, 12.);
        // 标题（下 10）接列表（上 10）= 10，标题（下 10）接段落（上 0）= 10。
        let g = spacing(&parse("## 标题\n- 甲"), &Style::MEMBER);
        assert_eq!(g[1].0, 10.);
    }

    #[test]
    fn table_keeps_alignment_and_sizes_columns_by_content() {
        let b = parse("| 名字 | 数量 | 说明 |\n|:--|--:|:--:|\n| 甲 | 12 | 一段比较长的说明文字 |");
        let Block::Table(rows, align) = &b[0] else { panic!() };
        assert_eq!(align, &vec![Align::Left, Align::Right, Align::Center]);
        let w = table_col_widths(rows, 13.);
        assert!(w[2] > w[0] && w[0] >= 4. * 13. + 24.);
    }

    #[test]
    fn links_inside_backticks_are_plain_text() {
        let segs = super::line_segs("看 `![x](C:\\a.png)` 再看 [f](C:\\b.txt)");
        let links: Vec<_> = segs.iter().filter_map(|s| match s { super::Seg::Link(l) => Some(l.path.clone()), _ => None }).collect();
        assert_eq!(links, vec!["C:\\b.txt".to_string()]);
        assert!(matches!(&segs[0], super::Seg::Text(t) if t.contains("`![x](C:\\a.png)`")));
    }

    #[test]
    fn flow_tokens_rejoin_and_break_at_cjk_and_spaces() {
        let t = "打开 the report.md 看看，好的";
        let toks = super::flow_tokens(t);
        assert_eq!(toks.concat(), t);
        assert!(toks.len() > 5 && toks.iter().all(|s| !s.is_empty()));
        assert!(!toks.iter().any(|s| s.starts_with('，'))); // 标点不排行首
    }

    #[test]
    fn finds_local_image_and_file_links_only() {
        let l = local_links("看 ![截图](D:\\a\\b.png) 和 [报告](C:/x/r.md) 以及 [网页](https://x.com) [空]() ");
        assert_eq!(l.len(), 2);
        assert!(l[0].image && l[0].label == "截图" && l[0].path == "D:\\a\\b.png");
        assert!(!l[1].image && l[1].path == "C:/x/r.md");
        // 尖括号包路径、file:/// 解码、没写说明时用文件名。
        let l = local_links("[](<C:\\a b\\c.txt>) [f](file:///C:/a%20b/c.txt)");
        assert_eq!(l[0].label, "c.txt");
        assert_eq!(l[0].path, "C:\\a b\\c.txt");
        assert_eq!(l[1].path, "C:/a b/c.txt");
        assert_eq!(local_links("`![x](C:\\a.png)`").len(), 1); // 链接识别本身不管反引号，行内由 line_segs 排除
    }
}
