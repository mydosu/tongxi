//! 几页共用的小件：线框图标、头像、颜色 token、图片解码。数值都取自 Chromium 里跑真实 CSS 的计算样式（tools/gen_ref.py）。

use std::{borrow::Cow, sync::Arc};

use gpui_kit::{prelude::FluentBuilder as _, *};

// 同席 token（src/theme.css）
pub const INK: u32 = 0x394057ff;
pub const LINE: u32 = 0x767eac24; // --glass-line rgb(118 126 172 / .14)
pub const ACCENT2: u32 = 0x7f74b4ff;
pub const SANS: &str = "Noto Sans SC";
pub const MONO: &str = "Cascadia Code";

/// 线框图标：main.ts 的 icons 表原样（24×24、描边 1.6、圆头）。
fn icon_svg(name: &str) -> &'static str {
    match name {
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "search" => r#"<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 4 4"/>"#,
        "archive" => r#"<path d="M4 8v12h16V8M3 4h18v4H3zM9 12h6"/>"#,
        "arrow" => r#"<path d="M5 12h14m-6-6 6 6-6 6"/>"#,
        "settings" => r#"<rect x="4" y="4" width="16" height="16" rx="4"/><path d="M8 8h8M8 12h8M8 16h5"/>"#,
        "group" => r#"<circle cx="9" cy="8" r="3"/><path d="M3 21v-2a6 6 0 0 1 12 0v2M16 5a3 3 0 0 1 0 6m2 4a5 5 0 0 1 3 5"/>"#,
        "palette" => r#"<path d="M12 3a9 9 0 1 0 0 18c1.2 0 1.8-.8 1.8-1.7 0-1.2-1-1.6-1-2.6 0-.9.7-1.6 1.6-1.6H17a4 4 0 0 0 4-4C21 6.6 17 3 12 3Z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="15" cy="7.5" r="1"/>"#,
        "history" => r#"<path d="M3.5 12a8.5 8.5 0 1 0 2.5-6"/><path d="M3 4v4h4"/><path d="M12 8v4.5l3 2"/>"#,
        "terminal" => r#"<rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="m7.5 9.5 3 2.5-3 2.5M12.5 15h4"/>"#,
        "external" => r#"<path d="M14 4h6v6"/><path d="M20 4l-9 9"/><path d="M19 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h5"/>"#,
        "more" => r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#,
        "panel" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/>"#,
        "check" => r#"<path d="m5 12 4 4L19 6"/>"#,
        "chat" => r#"<path d="M21 11.5a8.5 8.5 0 0 1-8.5 8.5H4l-2 2v-9.5A8.5 8.5 0 0 1 10.5 4h2A8.5 8.5 0 0 1 21 11.5Z"/>"#,
        "chevron" => r#"<path d="M9 5.25 15.75 12 9 18.75"/>"#, // 展开钮：16×16 viewBox 的 M6 3.5 10.5 8 6 12.5 放大到 24
        _ => r#"<path d="M21 11.5a8.5 8.5 0 0 1-8.5 8.5H4l-2 2v-9.5A8.5 8.5 0 0 1 10.5 4h2A8.5 8.5 0 0 1 21 11.5Z"/>"#,
    }
}

/// 图标走 GPUI 的 svg()（按文字色上色），资源从这里出；其余交给 gpui-kit 自带的图标包。
pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path.strip_prefix("tongxi/").and_then(|p| p.strip_suffix(".svg")) {
            let body = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##, icon_svg(name));
            return Ok(Some(body.into_bytes().into()));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> { gpui_kit::assets::Assets.list(path) }
}

pub fn icon(name: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(format!("tongxi/{name}.svg")).size(px(size)).flex_none().text_color(color.into())
}

/// 一圈「描边」：网页里是 box-shadow 0 0 0 Npx，GPUI 用扩散半径为 N 的零模糊阴影。
pub fn ring(color: Hsla, width: f32) -> BoxShadow { BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(width), inset: false } }

pub fn render_image(mut img: image::RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() { p.0.swap(0, 2); } // GPUI 的 RenderImage 是 BGRA
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

/// SVG 按 96px 栅格化一次（够 35px @2x）。交给 gpui 的 img() 会按 SVG 自己写的尺寸 ×2 栅格化：
/// 写 1em 的（Claude、Codex、Antigravity）只有 32px、放大发糊，Hermes 那张 1024 的成了 2048×2048、一张 16 MB。
pub fn svg_image(text: &str) -> Option<ImageSource> {
    let tree = resvg::usvg::Tree::from_str(text, &resvg::usvg::Options::default()).ok()?;
    const SIDE: u32 = 96;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(SIDE, SIDE)?;
    let size = tree.size();
    let scale = SIDE as f32 / size.width().max(size.height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut buffer = image::RgbaImage::from_raw(SIDE, SIDE, pixmap.take())?;
    for p in buffer.chunks_exact_mut(4) { gpui_kit::swap_rgba_pa_to_bgra(p); }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])).into())
}

/// data URL → 图片（头像、群头像、背景缩略图）。SVG 自己栅格化，其余交给 gpui 解码。
pub fn data_image(url: &str) -> Option<ImageSource> {
    use base64::Engine;
    let (head, b64) = url.split_once(',')?;
    let kind = head.trim_start_matches("data:image/").split(';').next()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let format = match kind {
        "png" => ImageFormat::Png, "jpeg" | "jpg" => ImageFormat::Jpeg, "webp" => ImageFormat::Webp, "gif" => ImageFormat::Gif,
        "svg+xml" => return svg_image(std::str::from_utf8(&bytes).ok()?),
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)).into())
}

/// 头像的几种画法（main.ts 的 avatar / customFace）。
pub enum Face { Image(ImageSource), Color(u32, SharedString), Letter(SharedString) }

/// 头像值（`color:#rrggbb` 或 data URL）→ Face；都不是就画首字。
pub fn face_of(value: Option<&str>, letter: &str) -> Face {
    let letter: SharedString = letter.chars().next().unwrap_or('·').to_string().into();
    match value {
        Some(v) if v.starts_with("color:#") && v.len() == 13 => Face::Color(u32::from_str_radix(&v[7..13], 16).unwrap_or(0x8c84c2) << 8 | 0xff, letter),
        Some(v) => data_image(v).map(Face::Image).unwrap_or(Face::Letter(letter)),
        None => Face::Letter(letter),
    }
}

/// 头像：图片铺满、纯色写首字；外圈一道白边 + 淡紫投影（avatar 的 box-shadow）。
pub fn face(f: &Face, size: f32, radius: f32, ring_w: f32) -> AnyElement {
    let shadow = if ring_w > 0. {
        let mut s = vec![ring(rgba(0xfffffff2).into(), ring_w)];
        if ring_w < 2. { s.push(BoxShadow { color: rgba(0x7e74be47).into(), offset: point(px(0.), px(3.)), blur_radius: px(10.), spread_radius: px(0.), inset: false }); }
        s
    } else { Vec::new() };
    let base = div().size(px(size)).flex_none().rounded(px(radius)).shadow(shadow);
    match f {
        Face::Image(i) => base.child(img(i.clone()).size(px(size)).rounded(px(radius))).into_any_element(),
        Face::Color(c, letter) => base.bg(rgba(*c)).flex().items_center().justify_center().text_size(px(size * 0.48)).font_weight(FontWeight::SEMIBOLD).text_color(white()).child(letter.clone()).into_any_element(),
        Face::Letter(letter) => base.bg(rgba(0xffffffcc)).flex().items_center().justify_center().text_size(px(size * 0.48)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x636c79)).child(letter.clone()).into_any_element(),
    }
}

/// 页头（chat-header）：高 68、下边一道细线；左边 h1 17px + p 12px，右边动作按钮。窗口 ≤980 时左内边距 18。
/// 只有左侧非交互标题空白区挂 `WindowControlArea::Drag`；右侧 `actions` 与最右 184px 窗口按钮预留区绝不挂 Drag，避免 Windows `WM_NCHITTEST` 吞掉点击。
pub fn page_header(narrow: bool, heading: impl IntoElement, actions: impl IntoElement) -> Stateful<Div> {
    div().id("chat-header").h(px(68.)).flex_none().flex().items_center().gap(px(14.)).pl(px(if narrow { 18. } else { 24. })).pr(px(184.))
        .border_b_1().border_color(rgba(LINE))
        .child(div().id("chat-header-drag").flex().items_center().gap(px(13.)).flex_1().min_w_0().h_full().window_control_area(WindowControlArea::Drag).child(heading))
        .child(actions)
}

pub fn title_block(title: impl Into<SharedString>, subtitle: impl Into<SharedString>) -> Div {
    div().flex().flex_col().min_w_0()
        .child(div().text_size(px(17.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).truncate().child(title.into()))
        .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x666d8c)).truncate().child(subtitle.into()))
}

/// 次按钮在页头里的样子（.header-actions .secondary）：透明底、11px、悬停淡白。
pub fn header_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).h(px(32.)).px(px(12.)).rounded(px(8.)).flex().items_center().text_size(px(11.)).text_color(rgb(0x5d6788)).cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffff8c))).child(label.into())
}

/// 文字按钮（.text-button）：12px、3px 10px 内边距、8px 圆角。
pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).px(px(10.)).py(px(3.)).rounded(px(8.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x666d8c)).cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffff8c))).child(label.into())
}

/// 主按钮：按钮色纯色、白字，悬停亮度低 6%（theme.css .primary）。
pub fn primary_button(id: impl Into<ElementId>, btn: Hsla, label: impl Into<SharedString>, disabled: bool) -> Stateful<Div> {
    div().id(id).h(px(37.)).px(px(16.)).rounded(px(11.)).flex().items_center().gap(px(9.)).bg(btn).text_size(px(12.5)).text_color(white())
        .when(disabled, |d| d.opacity(0.55)).when(!disabled, |d| d.cursor_pointer().hover(|d| d.bg(hsla(btn.h, btn.s, (btn.l - 0.06).max(0.), 1.))))
        .child(label.into())
}
