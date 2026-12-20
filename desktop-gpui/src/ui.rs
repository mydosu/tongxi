//! 几页共用的小件：线框图标、头像、颜色 token、图片解码、悬停提示、复选框、弹窗壳、浮层下拉、输入框高度与称呼替换。
//! 数值取自 Chromium 里跑真实 CSS 的计算样式（tools/gen_ref.py）与 src/theme.css。

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{prelude::FluentBuilder as _, *};

// 同席 token（src/theme.css）
pub const INK: u32 = 0x394057ff;
pub const LINE: u32 = 0x767eac24; // --glass-line rgb(118 126 172 / .14)
pub const ACCENT2: u32 = 0x7f74b4ff;
pub const SANS: &str = "Noto Sans SC";
pub const MONO: &str = "Cascadia Code";

// 输入框自动增高与拖拽调高常量（main.ts resizeComposer + COMPOSER_HEIGHT，G-027）
pub const COMPOSER_HEIGHT_KEY: &str = "hub.composerHeight";
#[allow(dead_code)]
pub const COMPOSER_MIN_H: f32 = 28.5;
#[allow(dead_code)]
pub const COMPOSER_AUTO_MAX_H: f32 = 200.0;
#[allow(dead_code)]
pub const COMPOSER_DRAG_MAX_H: f32 = 420.0;

/// 线框图标：main.ts 的 icons 表全量 20 个 + chevron（24×24、描边 1.6、圆头，G-060）。
fn icon_svg(name: &str) -> &'static str {
    match name {
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "folder" => r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#,
        "history" => r#"<path d="M3.5 12a8.5 8.5 0 1 0 2.5-6"/><path d="M3 4v4h4"/><path d="M12 8v4.5l3 2"/>"#,
        "external" => r#"<path d="M14 4h6v6"/><path d="M20 4l-9 9"/><path d="M19 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h5"/>"#,
        "terminal" => r#"<rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="m7.5 9.5 3 2.5-3 2.5M12.5 15h4"/>"#,
        "search" => r#"<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 4 4"/>"#,
        "chat" => r#"<path d="M21 11.5a8.5 8.5 0 0 1-8.5 8.5H4l-2 2v-9.5A8.5 8.5 0 0 1 10.5 4h2A8.5 8.5 0 0 1 21 11.5Z"/>"#,
        "group" => r#"<circle cx="9" cy="8" r="3"/><path d="M3 21v-2a6 6 0 0 1 12 0v2M16 5a3 3 0 0 1 0 6m2 4a5 5 0 0 1 3 5"/>"#,
        "more" => r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#,
        "archive" => r#"<path d="M4 8v12h16V8M3 4h18v4H3zM9 12h6"/>"#,
        "arrow" => r#"<path d="M5 12h14m-6-6 6 6-6 6"/>"#,
        "back" => r#"<path d="m15 6-6 6 6 6"/>"#,
        "settings" => r#"<rect x="4" y="4" width="16" height="16" rx="4"/><path d="M8 8h8M8 12h8M8 16h5"/>"#,
        "check" => r#"<path d="m5 12 4 4L19 6"/>"#,
        "lock" => r#"<rect x="5" y="10" width="14" height="11" rx="3"/><path d="M8 10V7a4 4 0 0 1 8 0v3M12 14v3"/>"#,
        "close" => r#"<path d="m6 6 12 12M6 18 18 6"/>"#,
        "edit" => r#"<path d="m15 5 4 4M4 20l5-1L20 8l-4-4L5 15z"/>"#,
        "palette" => r#"<path d="M12 3a9 9 0 1 0 0 18c1.2 0 1.8-.8 1.8-1.7 0-1.2-1-1.6-1-2.6 0-.9.7-1.6 1.6-1.6H17a4 4 0 0 0 4-4C21 6.6 17 3 12 3Z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="15" cy="7.5" r="1"/>"#,
        "panel" => r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/>"#,
        "camera" => r#"<path d="M4 8.5A2.5 2.5 0 0 1 6.5 6h1.3l1.4-2h5.6l1.4 2h1.3A2.5 2.5 0 0 1 20 8.5v8a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 16.5z"/><circle cx="12" cy="12.5" r="3.2"/>"#,
        "chevron" => r#"<path d="M9 5.25 15.75 12 9 18.75"/>"#, // 展开钮：16×16 viewBox 的 M6 3.5 10.5 8 6 12.5 放大到 24
        _ => r#"<path d="M21 11.5a8.5 8.5 0 0 1-8.5 8.5H4l-2 2v-9.5A8.5 8.5 0 0 1 10.5 4h2A8.5 8.5 0 0 1 21 11.5Z"/>"#,
    }
}

/// 图标走 GPUI 的 svg()（按文字色上色），资源从这里出；其余交给 gpui-kit 自带的图标包。
pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path.strip_prefix("tongxi/").and_then(|p| p.strip_suffix(".svg")) {
            let body = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
                icon_svg(name)
            );
            return Ok(Some(body.into_bytes().into()));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

pub fn icon(name: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(format!("tongxi/{name}.svg")).size(px(size)).flex_none().text_color(color.into())
}

/// 后端报错/提示文案中的「主脑」按当前称呼替换并自动补中英混排空格（src/leader.ts relabel，G-030）。
pub fn relabel(text: &str, leader: &str) -> String {
    let leader = if leader.trim().is_empty() { "Leader" } else { leader };
    if !text.contains("主脑") {
        return text.to_string();
    }
    let is_cjk = |c: Option<char>| c.is_some_and(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev_char: Option<char> = None;
    while let Some(idx) = rest.find("主脑") {
        let before = &rest[..idx];
        out.push_str(before);
        if let Some(ch) = before.chars().next_back() {
            prev_char = Some(ch);
        }
        let after = &rest[idx + "主脑".len()..];
        let next_char = after.chars().next();
        let replaced = crate::inquiries::ld(leader, is_cjk(prev_char), is_cjk(next_char));
        prev_char = replaced.chars().next_back().or(prev_char);
        out.push_str(&replaced);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// 全局玻璃悬停提示（src/tooltip.ts + theme.css .hover-tip，G-025）。
struct HoverTipView(SharedString);

impl Render for HoverTipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(320.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(rgba(0xffffffdb))
            .border_1()
            .border_color(rgba(0xffffffeb))
            .shadow(vec![
                BoxShadow {
                    color: rgba(0x50568c29).into(),
                    offset: point(px(0.), px(8.)),
                    blur_radius: crate::ui::css_blur(24.),
                    spread_radius: px(0.),
                    inset: false,
                },
                BoxShadow {
                    color: rgba(0xffffffff).into(),
                    offset: point(px(0.), px(1.)),
                    blur_radius: crate::ui::css_blur(0.),
                    spread_radius: px(0.),
                    inset: true,
                },
            ])
            .font_family(SANS)
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(rgb(0x4b5373))
            .child(self.0.clone())
    }
}

/// 返回可直接传入 GPUI `.tooltip(...)` 的玻璃悬停提示构造器（G-025）。
pub fn hover_tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_window, cx| cx.new(|_| HoverTipView(text.clone())).into()
}

/// 一圈「描边」：网页里是 box-shadow 0 0 0 Npx，GPUI 用扩散半径为 N 的零模糊阴影。
/// 照抄 CSS `box-shadow` 的模糊半径用这个：gpui 把 `blur_radius` 直接当高斯 σ，CSS 的模糊半径是 2σ，
/// 原样填进去投影会糊一倍、铺开一倍远。
pub fn css_blur(css_px: f32) -> Pixels {
    px(css_px / 2.)
}

/// 圆形（或大圆角）元素外的一圈（CSS `box-shadow: 0 0 0 Wpx`）。gpui 画 spread 阴影时圆角不跟着放大，
/// 小圆外那圈会画成圆角方框；所以改成一块四边各大出 `w`、圆角 `radius` 的底板，放在被圈元素前面（底下）。
/// 父元素要 `relative`（或本身 absolute），且不能有自己的底色（底色会盖在底板下面，看不到圈）。
pub fn ring_plate(w: f32, radius: f32, color: Hsla) -> Div {
    div().absolute().top(px(-w)).left(px(-w)).right(px(-w)).bottom(px(-w)).rounded(px(radius)).bg(color)
}

/// 带外圈的圆点：`size` 大小可接着定位，`halo` 为 `None` 时就是普通圆点。
pub fn ringed_dot(size: f32, color: impl Into<Hsla>, halo: Option<(Hsla, f32)>) -> Div {
    div().relative().size(px(size)).flex_none()
        .when_some(halo, |d, (c, w)| d.child(ring_plate(w, size / 2. + w, c)))
        .child(div().size_full().rounded_full().bg(color.into()))
}

pub fn ring(color: Hsla, width: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: crate::ui::css_blur(0.),
        spread_radius: px(width),
        inset: false,
    }
}

pub fn render_image(mut img: image::RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() {
        p.0.swap(0, 2); // GPUI 的 RenderImage 是 BGRA
    }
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
    for p in buffer.chunks_exact_mut(4) {
        gpui_kit::swap_rgba_pa_to_bgra(p);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])).into())
}

/// data URL → 图片（头像、群头像、背景缩略图）。SVG 自己栅格化，其余交给 gpui 解码。
pub fn data_image(url: &str) -> Option<ImageSource> {
    use base64::Engine;
    let (head, b64) = url.split_once(',')?;
    let kind = head.trim_start_matches("data:image/").split(';').next()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let format = match kind {
        "png" => ImageFormat::Png,
        "jpeg" | "jpg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg+xml" => return svg_image(std::str::from_utf8(&bytes).ok()?),
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)).into())
}

/// 成员 7 色 `accent` 底色与文字色（styles.css:122-128，G-031）。
pub fn accent_colors(accent: &str) -> Option<(u32, u32)> {
    match accent {
        "amber" => Some((0xf0e9d7, 0x9d8142)),
        "green" => Some((0xe2e5e8, 0x59616c)),
        "blue" => Some((0xe0e9f2, 0x5b7c9f)),
        "rose" => Some((0xf1e3e1, 0xa77979)),
        "orange" => Some((0xf4e6dc, 0xb06d45)),
        "teal" => Some((0xdfeceb, 0x4f8580)),
        "violet" => Some((0xe9e3f5, 0x6c58a0)),
        _ => None,
    }
}

/// 头像的几种画法（main.ts 的 avatar / customFace，G-031）。
pub enum Face {
    Image(ImageSource),
    Color(u32, SharedString),
    GroupColor(u32),
    Accent(u32, u32, SharedString),
    Letter(SharedString),
}

/// 头像值（`color:#rrggbb` 或 data URL）→ Face；都不是就画首字。
pub fn face_of(value: Option<&str>, letter: &str) -> Face {
    face_with_accent(value, letter, None)
}

/// 带成员 `accent` 配色的头像解析（G-031）。
pub fn face_with_accent(value: Option<&str>, letter: &str, accent: Option<&str>) -> Face {
    let letter: SharedString = letter.chars().next().unwrap_or('·').to_string().into();
    let fallback = || match accent.and_then(accent_colors) {
        Some((bg, fg)) => Face::Accent(bg, fg, letter.clone()),
        None => Face::Letter(letter.clone()),
    };
    match value {
        Some(v) if v.starts_with("color:#") && v.len() == 13 => {
            Face::Color(u32::from_str_radix(&v[7..13], 16).unwrap_or(0x8c84c2) << 8 | 0xff, letter)
        }
        Some(v) => data_image(v).map(Face::Image).unwrap_or_else(fallback),
        None => fallback(),
    }
}

/// 群聊自定义头像解析：`color:#rrggbb` 画白色 `group` 图标，data URL 画图片，缺省画淡灰群图标（G-031）。
pub fn group_face_of(value: Option<&str>) -> Face {
    match value {
        Some(v) if v.starts_with("color:#") && v.len() == 13 => {
            Face::GroupColor(u32::from_str_radix(&v[7..13], 16).unwrap_or(0x8c84c2) << 8 | 0xff)
        }
        Some(v) => data_image(v).map(Face::Image).unwrap_or(Face::GroupColor(0xe2e5e8ff)),
        None => Face::GroupColor(0xe2e5e8ff),
    }
}

/// 头像：图片铺满、纯色写首字、纯色群头像画白色群图标；外圈一道白边 + 淡紫投影（avatar 的 box-shadow）。
pub fn face(f: &Face, size: f32, radius: f32, ring_w: f32) -> AnyElement {
    let face = face_body(f, size, radius, ring_w);
    if ring_w <= 0. {
        return face;
    }
    // 白圈（box-shadow: 0 0 0 Wpx 白 .95）垫在底下，见 ring_plate。
    div().relative().size(px(size)).flex_none()
        .child(ring_plate(ring_w, radius + ring_w, rgba(0xfffffff2).into()))
        .child(face)
        .into_any_element()
}

fn face_body(f: &Face, size: f32, radius: f32, ring_w: f32) -> AnyElement {
    let shadow = if ring_w > 0. && ring_w < 2. {
        vec![BoxShadow {
            color: rgba(0x7e74be47).into(),
            offset: point(px(0.), px(3.)),
            blur_radius: crate::ui::css_blur(10.),
            spread_radius: px(0.),
            inset: false,
        }]
    } else {
        Vec::new()
    };
    let base = div().size(px(size)).flex_none().rounded(px(radius)).shadow(shadow);
    match f {
        Face::Image(i) => base.child(img(i.clone()).size(px(size)).rounded(px(radius))).into_any_element(),
        Face::Color(c, letter) => base
            .bg(rgba(*c))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.48))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(white())
            .child(letter.clone())
            .into_any_element(),
        Face::GroupColor(c) => {
            let fg: Hsla = if *c == 0xe2e5e8ff { rgb(0x636c79).into() } else { white() };
            base.bg(rgba(*c))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("group", (size * 0.57).max(12.), fg))
                .into_any_element()
        }
        Face::Accent(bg, fg, letter) => base
            .bg(rgb(*bg))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.48))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(*fg))
            .child(letter.clone())
            .into_any_element(),
        Face::Letter(letter) => base
            .bg(rgba(0xffffffcc))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.48))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0x636c79))
            .child(letter.clone())
            .into_any_element(),
    }
}

/// 带多席位编号角标（`.seat-badge`）的头像（theme.css:350-353，G-031）。
#[allow(dead_code)]
pub fn face_with_badge(
    f: &Face,
    size: f32,
    radius: f32,
    ring_w: f32,
    badge: Option<&str>,
    btn: Hsla,
) -> AnyElement {
    let base = face(f, size, radius, ring_w);
    let Some(num) = badge.filter(|s| !s.is_empty()) else {
        return base;
    };
    let compact = size <= 22.0;
    let badge_h = if compact { 11.0 } else { 14.0 };
    let font_sz = if compact { 7.0 } else { 9.0 };
    let offset = if compact { -3.0 } else { -4.0 };
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .child(base)
        .child(
            div()
                .absolute()
                .right(px(offset))
                .bottom(px(offset))
                .child(ring_plate(1.5, badge_h / 2.0 + 1.5, white()))
                .child(div()
                    .min_w(px(badge_h))
                    .h(px(badge_h))
                    .px(px(3.))
                    .rounded(px(badge_h / 2.0))
                    .bg(btn)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family("Segoe UI")
                    .text_size(px(font_sz))
                    .line_height(px(badge_h))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(white())
                    .child(num.to_string()),
                ),
        )
        .into_any_element()
}

/// 未自定头像的群聊双成员叠放头像（`.avatar.group-avatar.paired`，theme.css:868-871，G-031）。
#[allow(dead_code)]
pub fn paired_group_face(a: &Face, b: &Face, size: f32) -> AnyElement {
    paired_group_face_with_badges(a, b, size, None, None, white())
}

/// 带可选右下角工位角标的群聊双成员叠放头像（R2-2）。
pub fn paired_group_face_with_badges(
    a: &Face,
    b: &Face,
    size: f32,
    badge_a: Option<&str>,
    badge_b: Option<&str>,
    btn: Hsla,
) -> AnyElement {
    let sub = (size * 0.66).round();
    let rad = (sub * 0.35).round();
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .child(div().absolute().top_0().left_0().child(face_with_badge(a, sub, rad, 1.5, badge_a, btn)))
        .child(div().absolute().bottom_0().right_0().child(face_with_badge(b, sub, rad, 1.5, badge_b, btn)))
        .into_any_element()
}

/// 页头（chat-header）：高 68、下边一道细线；左边 heading（不含 Drag，确保头像点击与标题双击不被 Windows 吞掉），
/// 中间弹性空白区 `chat-header-drag` 挂 `WindowControlArea::Drag`，右边动作按钮。窗口 ≤980 时左内边距 18（G-032）。
pub fn page_header(narrow: bool, heading: impl IntoElement, actions: impl IntoElement) -> Stateful<Div> {
    div()
        .id("chat-header")
        .h(px(68.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(14.))
        .pl(px(if narrow { 18. } else { 24. }))
        .pr(px(184.))
        .border_b_1()
        .border_color(rgba(LINE))
        .child(div().flex().items_center().gap(px(13.)).min_w_0().child(heading))
        .child(
            div()
                .id("chat-header-drag")
                .flex_1()
                .min_w(px(16.))
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        )
        .child(actions)
}

pub fn title_block(title: impl Into<SharedString>, subtitle: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .text_size(px(17.))
                .line_height(px(25.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgba(INK))
                .truncate()
                .child(title.into()),
        )
        .child(
            div()
                .mt(px(4.))
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(rgb(0x666d8c))
                .truncate()
                .child(subtitle.into()),
        )
}

/// 次按钮在页头里的样子（.header-actions .secondary）：透明底、11px、悬停淡白。
pub fn header_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .text_size(px(11.))
        .text_color(rgb(0x5d6788))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffff8c)))
        .child(label.into())
}

/// 文字按钮（.text-button）：12px、3px 10px 内边距、8px 圆角。
pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.))
        .py(px(3.))
        .rounded(px(8.))
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(rgb(0x666d8c))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffff8c)))
        .child(label.into())
}

/// 主按钮：按钮色纯色、白字，悬停亮度低 6%（theme.css .primary）。
pub fn primary_button(
    id: impl Into<ElementId>,
    btn: Hsla,
    label: impl Into<SharedString>,
    disabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(37.))
        .px(px(16.))
        .rounded(px(11.))
        .flex()
        .items_center()
        .gap(px(9.))
        .bg(btn)
        .text_size(px(12.5))
        .text_color(white())
        .when(disabled, |d| d.opacity(0.55))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|d| d.bg(hsla(btn.h, btn.s, (btn.l - 0.06).max(0.), 1.)))
        })
        .child(label.into())
}

/// 全站统一复选框：16×16 圆角 5px 淡紫框、选中按钮色白勾 SVG（theme.css:909-912, 930，G-060）。
#[allow(dead_code)]
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    btn: Hsla,
    disabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(16.))
        .flex_none()
        .rounded(px(5.))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| d.bg(btn).border_color(btn).child(icon("check", 11., white())))
        .when(!checked, |d| d.bg(rgba(0xffffff73)).border_color(rgba(0xa598d899)))
        .when(disabled, |d| d.opacity(0.55))
        .when(!disabled, |d| d.cursor_pointer())
}

/// 防「弹窗内拖选拖到遮罩外松手误关」的遮罩状态标记（main.ts:455-466，G-028）。
#[allow(dead_code)]
#[derive(Clone, Default)]
pub struct ModalBackdropGuard(pub Rc<Cell<bool>>);

impl ModalBackdropGuard {
    #[allow(dead_code)]
    pub fn mark_down(&self) {
        self.0.set(true);
    }
    #[allow(dead_code)]
    pub fn clear(&self) {
        self.0.set(false);
    }
    #[allow(dead_code)]
    pub fn take_if_down(&self) -> bool {
        self.0.replace(false)
    }
}

thread_local! {
    static MODAL_BACKDROP: RefCell<Option<Arc<RenderImage>>> = const { RefCell::new(None) };
    static FLIPPED_DROPDOWNS: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
}

/// 登记本帧已合成缓存的整窗磨砂底图，供 `modal_shell` 在所有弹窗下方统一铺开（R2-1）。
pub fn set_modal_backdrop(bg: Option<Arc<RenderImage>>) {
    MODAL_BACKDROP.with(|cell| *cell.borrow_mut() = bg);
}

fn modal_backdrop() -> Option<Arc<RenderImage>> {
    MODAL_BACKDROP.with(|cell| cell.borrow().clone())
}

/// 判断下拉浮层是否应向上翻转，防止底部被窗口裁切；双向加迟滞防来回跳变（R4-A-1）。
pub fn should_flip_dropdown(
    currently_flipped: bool,
    top_y: f32,
    bottom_y: f32,
    menu_h: f32,
    trigger_h: f32,
    vp_h: f32,
) -> bool {
    const EDGE: f32 = 8.0;
    const GAP: f32 = 4.0;
    if !currently_flipped {
        let avail_below = (vp_h - EDGE) - top_y;
        let trigger_top = top_y - (trigger_h + GAP);
        let avail_above = trigger_top - GAP - EDGE;
        bottom_y > vp_h - EDGE && avail_above > avail_below
    } else {
        let hypothetical_top = bottom_y + GAP + trigger_h + GAP;
        let hypothetical_avail_below = (vp_h - EDGE) - hypothetical_top;
        // 向下已经完整放得下再翻回向下，否则继续保持朝上
        hypothetical_avail_below < menu_h + GAP
    }
}

/// 统一模态弹窗壳（styles.css:250-264, theme.css:245-258, 1035，G-028 / G-067 / R4-A-2,3）：
/// - 100% 不透明的重度磨砂整窗背景 + Tauri 同款淡紫压色 `rgb(64 62 100 / .2)`，彻底隔绝底层细线；
/// - 卡片 padding 27px、标题栏下方留白 22px、圆角 18px、白亮描边 + 24/80 投影；
/// - 配合 `ModalBackdropGuard`，只有 `mousedown` 和 `click` 都在遮罩上才触发 `on_close`。
#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub fn modal_shell(
    id: impl Into<ElementId>,
    width: f32,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    backdrop_alpha: f32,
    guard: ModalBackdropGuard,
    body: AnyElement,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on_close = Rc::new(on_close);
    let close_btn_cb = Rc::clone(&on_close);
    let close_bg_cb = Rc::clone(&on_close);
    let guard_down = guard.clone();
    let guard_click = guard.clone();
    let guard_inner = guard;
    let subtitle_str: SharedString = subtitle.into();
    let alpha = backdrop_alpha.clamp(0.0, 1.0);
    let bg_img = modal_backdrop();

    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .when(bg_img.is_none(), |d| d.bg(rgba(0x403e64ff).opacity(0.20 * alpha)))
        .flex()
        .items_center()
        .justify_center()
        .p(px(20.))
        .on_mouse_down(MouseButton::Left, move |_, _, _| guard_down.mark_down())
        .on_click(move |ev, window, cx| {
            if guard_click.take_if_down() {
                close_bg_cb(ev, window, cx);
            }
        })
        .when_some(bg_img.filter(|_| alpha > 0.001), |d, bg| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(alpha)
                    .child(img(bg).size_full().object_fit(ObjectFit::Fill))
                    .child(div().absolute().inset_0().bg(rgba(0x403e64ff).opacity(0.20))),
            )
        })
        .child(
            div()
                .id("modal-card")
                .w(px(width))
                .max_w(relative(1.))
                .max_h(relative(0.9))
                .p(px(27.))
                .rounded(px(18.))
                .bg(rgba(0xfbfbffeb))
                .border_1()
                .border_color(rgba(0xffffffeb))
                .shadow(vec![BoxShadow {
                    color: rgba(0x464a8238).into(),
                    offset: point(px(0.), px(24.)),
                    blur_radius: crate::ui::css_blur(80.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .flex()
                .flex_col()
                .gap(px(0.))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    guard_inner.clear();
                    cx.stop_propagation();
                })
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .mb(px(22.))
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .line_height(px(28.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgba(INK))
                                        .child(title.into()),
                                )
                                .when(!subtitle_str.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_size(px(12.5))
                                            .line_height(px(22.))
                                            .text_color(rgb(0x666d8c))
                                            .child(subtitle_str),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id("modal-close-btn")
                                .size(px(32.))
                                .flex_none()
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0xffffffcc)))
                                .tooltip(hover_tip("关闭"))
                                .on_click(move |ev, window, cx| close_btn_cb(ev, window, cx))
                                .child(icon("close", 16., rgb(0x666d8c))),
                        ),
                )
                // 内容比卡片（限高 90%）还高时在卡片里滚动，不再溢出到卡片外、底部按钮够不着。
                .child(div().id("modal-body-scroll").min_h_0().overflow_y_scroll().child(body)),
        )
}

/// 统一浮层玻璃下拉选项（含固定前导 `✓` 勾槽与主题高亮，对齐 Chromium `base-select`，R4-A-1）。
pub fn dropdown_option(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    btn: Hsla,
) -> Stateful<Div> {
    let label_str: SharedString = label.into();
    div()
        .id(id)
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.5))
        .text_color(if selected { rgba(INK) } else { rgb(0x4b5373).into() })
        .when(selected, |d| d.bg(btn.opacity(0.14)).font_weight(FontWeight::MEDIUM))
        .cursor_pointer()
        .hover(move |d| d.bg(btn.opacity(0.10)))
        .child(
            div()
                .w(px(13.))
                .flex_none()
                .text_size(px(12.))
                .text_color(if selected { rgba(INK) } else { transparent_black().into() })
                .child(if selected { "✓" } else { "" }),
        )
        .child(div().flex_1().min_w_0().truncate().child(label_str))
}

/// 统一浮层玻璃下拉菜单（theme.css:838-844，G-051 / R4-A-1）：
/// 使用 `deferred` 脱离文档流盖在表单上方，下方放不下时自动向上翻，附带点击外部自动收起的能力。
#[allow(dead_code)]
pub fn dropdown_overlay(
    id: impl Into<ElementId>,
    top_px: f32,
    min_w: f32,
    max_h: f32,
    content: AnyElement,
) -> AnyElement {
    let elem_id: ElementId = id.into();
    let state_key = format!("{elem_id:?}");
    let flipped = FLIPPED_DROPDOWNS.with(|m| m.borrow().get(&state_key).copied().unwrap_or(false));
    let key_for_measure = state_key;
    let trigger_h = if top_px <= 40.0 { 32.0 } else { 34.0 };
    let flip_bottom = trigger_h + 4.0;

    deferred(
        div()
            .id(elem_id)
            .absolute()
            .when(!flipped, |d| d.top(px(top_px)))
            .when(flipped, |d| d.bottom(px(flip_bottom)))
            .left_0()
            .min_w(px(min_w))
            .max_h(px(max_h))
            .overflow_y_scroll()
            .occlude()
            .p(px(5.))
            .rounded(px(12.))
            .bg(rgba(0xfbfbfffa))
            .border_1()
            .border_color(rgba(LINE))
            .shadow(vec![BoxShadow {
                color: rgba(0x464a8224).into(),
                offset: point(px(0.), px(12.)),
                blur_radius: crate::ui::css_blur(28.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(content)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _cx| {
                        let vp_h = f32::from(window.viewport_size().height);
                        let top_y = f32::from(bounds.origin.y);
                        let bot_y = f32::from(bounds.bottom());
                        let menu_h = f32::from(bounds.size.height);
                        let want = should_flip_dropdown(flipped, top_y, bot_y, menu_h, trigger_h, vp_h);
                        if want != flipped {
                            FLIPPED_DROPDOWNS.with(|m| {
                                m.borrow_mut().insert(key_for_measure.clone(), want);
                            });
                            window.refresh();
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            ),
    )
    .with_priority(6)
    .into_any_element()
}

/// 按文本内容估算输入框自动高度（main.ts resizeComposer，G-027）。
/// 返回值位于 `[min_h, max_h]`，若用户手动拖高了 `custom_h` 则以 `custom_h` 为下限。
#[allow(dead_code)]
pub fn estimate_textarea_height(
    text: &str,
    content_width_px: f32,
    line_height_px: f32,
    min_h: f32,
    auto_max_h: f32,
    custom_h: Option<f32>,
) -> f32 {
    let chars_per_line = ((content_width_px / 13.0).floor() as usize).max(12);
    let mut visual_lines = 0usize;
    for raw_line in text.split('\n') {
        let weighted: usize = raw_line
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum();
        visual_lines += (weighted / chars_per_line) + 1;
    }
    let auto_h = (visual_lines.max(1) as f32 * line_height_px + 4.0).clamp(min_h, auto_max_h);
    match custom_h {
        Some(h) => auto_h.max(h.clamp(min_h, COMPOSER_DRAG_MAX_H)),
        None => auto_h,
    }
}

/// 输入框顶部 9px 隐形拖拽调高把手（theme.css .composer-resizer，G-027）：
/// 悬停或拖动时亮起 `btn` 细线，双击恢复默认高度。绝对定位压在输入带顶线上下各 4px（`top: -5px`），
/// 不占排版；输入带要 `relative`，把手放第一个子元素，免得盖住往上弹的浮层。
#[allow(dead_code)]
pub fn composer_resizer(
    id: impl Into<ElementId>,
    btn: Hsla,
    dragging: bool,
    on_start_drag: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let group_id = SharedString::from("composer-resizer-grp");
    div()
        .id(id)
        .group(group_id.clone())
        .absolute()
        .left_0()
        .right_0()
        .top(px(-5.))
        .h(px(9.))
        .cursor_ns_resize()
        .flex()
        .items_center()
        .tooltip(hover_tip("拖动调整输入框高度，双击恢复"))
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            if ev.click_count >= 2 {
                on_reset(ev, window, cx);
            } else {
                on_start_drag(ev, window, cx);
            }
        })
        .child(
            div()
                .w_full()
                .h(px(1.))
                .bg(if dragging { btn } else { transparent_black() })
                .group_hover(group_id, move |d| d.bg(btn)),
        )
}

#[cfg(test)]
mod tests {
    use super::{accent_colors, estimate_textarea_height, icon_svg, relabel};

    #[test]
    fn relabel_replaces_brain_with_cjk_spacing() {
        assert_eq!(relabel("主脑正在回复", "Leader"), "Leader 正在回复");
        assert_eq!(relabel("提交给主脑审核", "Leader"), "提交给 Leader 审核");
        assert_eq!(relabel("由主脑派活", "指挥官"), "由指挥官派活");
        assert_eq!(relabel("主脑", "Leader"), "Leader");
        assert_eq!(relabel("无关键词", "Leader"), "无关键词");
    }

    #[test]
    fn icons_include_all_six_added_svg_paths() {
        for name in ["folder", "back", "lock", "close", "edit", "camera"] {
            assert_ne!(icon_svg(name), icon_svg("__unknown__"), "missing icon {name}");
        }
    }

    #[test]
    fn accent_palette_matches_styles_css() {
        assert_eq!(accent_colors("amber"), Some((0xf0e9d7, 0x9d8142)));
        assert_eq!(accent_colors("violet"), Some((0xe9e3f5, 0x6c58a0)));
        assert_eq!(accent_colors("unknown"), None);
    }

    #[test]
    fn estimate_textarea_height_grows_and_clamps() {
        let single = estimate_textarea_height("你好", 600.0, 24.5, 28.5, 200.0, None);
        assert!((single - 28.5).abs() < 0.01);
        let multi = estimate_textarea_height("a\nb\nc\nd\ne", 600.0, 24.5, 28.5, 200.0, None);
        assert!(multi > 120.0 && multi <= 200.0);
        let dragged = estimate_textarea_height("a", 600.0, 24.5, 28.5, 200.0, Some(160.0));
        assert!((dragged - 160.0).abs() < 0.01);
    }

    #[test]
    fn modal_backdrop_store_roundtrips() {
        assert!(super::modal_backdrop().is_none());
        let img = super::render_image(image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255])));
        super::set_modal_backdrop(Some(img));
        assert!(super::modal_backdrop().is_some());
        super::set_modal_backdrop(None);
        assert!(super::modal_backdrop().is_none());
    }

    #[test]
    fn dropdown_flip_decision_respects_viewport_and_hysteresis() {
        // 下方空间不足且上方空间更大 -> 翻上去
        assert!(super::should_flip_dropdown(false, 680.0, 820.0, 140.0, 34.0, 720.0));
        // 下方足够 -> 保持向下
        assert!(!super::should_flip_dropdown(false, 200.0, 340.0, 140.0, 34.0, 720.0));
        // 已翻上去，且下方仍放不下完整菜单 -> 继续保持向上（不抖动）
        assert!(super::should_flip_dropdown(true, 460.0, 600.0, 140.0, 34.0, 720.0));
        // 窗口拉高后下方完全放得下 -> 翻回向下
        assert!(!super::should_flip_dropdown(true, 260.0, 400.0, 140.0, 34.0, 900.0));
    }
}
