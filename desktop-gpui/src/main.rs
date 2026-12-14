//! 同席 GPUI 小样：把现在的「项目成员会话」那一屏（侧栏 + 会话页）原样搬到 GPUI，只读打开正式库的副本。
//! 结构、文字、数值照 src/main.ts、project_agent_view.ts、agent_transcript.ts 和三份 CSS（v3.9.15，扁平化之后）。
//! 用法：tongxi-gpui-sample.exe [--db 路径] [--veil 0-100] [--open 会话id] [--scroll-to 条号] [--autoscroll] [--switch-test]
#![windows_subsystem = "windows"]

mod backdrop;
mod data;
mod md;

use std::{rc::Rc, sync::Arc, time::{Duration, Instant, SystemTime}};

use backdrop::{Mode, Veil};
use data::{Conv, Entry, Face, Store};
use gpui_kit::component::{
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    message_scroller::{MessageScroller, MessageScrollerState},
    Theme,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use image::RgbaImage;
use md::SANS;

const DEFAULT_DB: &str = r"D:\AI\tongxi\_tmp\gpui\hub-copy.db";
const LOG: &str = r"D:\AI\tongxi\_tmp\gpui\sample.log";
const BUILTIN_THEMES: &str = r"D:\AI\tongxi\src\assets\themes";
const BRAND: &str = include_str!("../../src/assets/brand.svg");
const TAURI_CONF: &str = include_str!("../../src-tauri/tauri.conf.json");

// 同席 token 与计算出来的颜色（取自 Chromium 里跑真实 CSS 的 getComputedStyle，见 tools/gen_ref.py）
const INK: u32 = 0x394057ff;
const LINE: u32 = 0x767eac24; // --glass-line rgb(118 126 172 / .14)
const ACCENT2: u32 = 0x7f74b4ff;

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
        "chevron" => r#"<path d="M9 5.25 15.75 12 9 18.75"/>"#, // 展开钮：16×16 viewBox 的 M6 3.5 10.5 8 6 12.5 放大到 24
        _ => "",
    }
}

/// 图标走 GPUI 的 svg()（按文字色上色），资源从这里出；其余交给 gpui-kit 自带的图标包。
struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(name) = path.strip_prefix("tongxi/").and_then(|p| p.strip_suffix(".svg")) {
            let body = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##, icon_svg(name));
            return Ok(Some(body.into_bytes().into()));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> { gpui_kit::assets::Assets.list(path) }
}
fn icon(name: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(format!("tongxi/{name}.svg")).size(px(size)).flex_none().text_color(color.into())
}

fn log(line: String) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(LOG) {
        let _ = writeln!(f, "{line}");
    }
}
fn epoch_ms() -> u128 { SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() }

struct Args { db: String, veil: Option<f32>, open: Option<String>, scroll_to: Option<usize>, autoscroll: bool, switch_test: bool }
fn args() -> Args {
    let mut a = Args { db: DEFAULT_DB.into(), veil: None, open: None, scroll_to: None, autoscroll: false, switch_test: false };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--db" => a.db = it.next().expect("--db 路径"),
            "--veil" => a.veil = it.next().and_then(|v| v.parse().ok()),
            "--open" => a.open = it.next(),
            "--scroll-to" => a.scroll_to = it.next().and_then(|v| v.parse().ok()),
            "--autoscroll" => a.autoscroll = true,
            "--switch-test" => a.switch_test = true,
            _ => {}
        }
    }
    a
}

/// 当前主题：copy_db.py 从 WebView 的 localStorage 抄进副本 metadata 的 gpui_sample_theme；没有就用内置晨雾。
fn theme(store: &Store) -> (Option<RgbaImage>, Mode, f32) {
    let saved: serde_json::Value = store.meta("gpui_sample_theme").and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
    let id = saved["id"].as_str().unwrap_or("chenwu").to_string();
    let veil = saved["veil"].as_f64().unwrap_or(50.0) as f32;
    if let Some(custom) = id.strip_prefix("custom:") {
        let row: Option<(String, String)> = store.db.query_row("select image, mode from backgrounds where id = ?", [custom], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        if let Some((url, mode)) = row {
            use base64::Engine;
            let bytes = url.split_once(',').and_then(|(_, b)| base64::engine::general_purpose::STANDARD.decode(b).ok());
            if let Some(img) = bytes.and_then(|b| image::load_from_memory(&b).ok()) {
                // shortcut: 彩底立绘（四边不白）同席是普通叠放不正片叠底、暗图会加厚面板，这里都没做；换到这类图再补。
                return (Some(img.to_rgba8()), if mode == "figure" { Mode::Figure } else { Mode::Cover }, veil);
            }
        }
    }
    let file = format!(r"{BUILTIN_THEMES}\{}.webp", if id.starts_with("custom:") { "chenwu" } else { &id });
    (image::open(file).ok().map(|i| i.to_rgba8()), Mode::Cover, veil)
}

fn render_image(mut img: RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() { p.0.swap(0, 2); } // GPUI 的 RenderImage 是 BGRA
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

/// 侧栏宽：theme.css 默认 252，窗口 ≤1120 时 236。
fn sidebar_width(window_w: f32) -> f32 { if window_w <= 1120.0 { 236.0 } else { 252.0 } }

#[derive(Clone, Copy, PartialEq)]
enum Filter { All, Direct, Group }

struct Auto { up: bool, ix: usize, last: Option<Instant>, frames: Vec<f32> }

/// 附件缩略图：后台线程解码、缩到 68×68（显示 34px 的两倍）再缓存。直接 img(路径) 会把原图按原尺寸解码并一直留着，
/// 3906 条那个会话有 157 张截图，滚一遍多占约 300 MB；缩好后一共约 3 MB。None = 正在解码。
struct Thumbs(std::collections::HashMap<std::path::PathBuf, Option<Arc<RenderImage>>>);

fn thumb(thumbs: &Entity<Thumbs>, path: &std::path::Path, cx: &mut App) -> Option<Arc<RenderImage>> {
    if let Some(done) = thumbs.read(cx).0.get(path) { return done.clone(); }
    thumbs.update(cx, |t, _| { t.0.insert(path.to_path_buf(), None); });
    let (thumbs, path) = (thumbs.clone(), path.to_path_buf());
    cx.spawn(async move |cx| {
        let file = path.clone();
        let image = cx.background_executor().spawn(async move { image::open(&file).ok().map(|i| render_image(i.thumbnail(68, 68).to_rgba8())) }).await;
        // 解码失败（文件没了）就一直留空，不反复重试。
        if let Some(image) = image { let _ = thumbs.update(cx, |t, cx| { t.0.insert(path, Some(image)); cx.notify(); }); }
    }).detach();
    None
}

struct Sample {
    store: Store,
    convs: Vec<Conv>,
    /// 打开的项目成员会话：(群在 convs 里的下标, 席位在 rooms 里的下标)
    open: (usize, usize),
    expanded: Option<usize>,
    filter: Filter,
    entries: Rc<Vec<Entry>>,
    thumbs: Entity<Thumbs>,
    scroller: Entity<MessageScrollerState>,
    input: Entity<TextareaState>,
    search: Entity<InputState>,
    sidebar_scroll: ScrollHandle,
    picture: Option<RgbaImage>,
    mode: Mode,
    veil: Veil,
    btn: Hsla,
    btn_soft: Hsla,
    backdrop: Option<((Size<Pixels>, f32), Arc<RenderImage>)>,
    brand: ImageSource,
    version: SharedString,
    started: Instant,
    first_frame: bool,
    switching: Option<(Instant, f32)>,
    scroll_to: Option<usize>,
    autoscroll: bool,
    switch_test: bool,
    auto: Option<Auto>,
    _subscriptions: Vec<Subscription>,
}

impl Sample {
    fn new(args: Args, started: Instant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = Store::open(&args.db);
        let convs = store.conversations();
        // 默认打开指定的成员会话，没指定就打开消息最多的那条（3906 条，量长会话用）。
        let rooms = convs.iter().enumerate().flat_map(|(g, c)| c.rooms.iter().enumerate().map(move |(r, room)| (g, r, room)));
        let open = match &args.open {
            Some(id) => rooms.clone().find(|(_, _, room)| &room.conv == id).map(|(g, r, _)| (g, r)),
            None => None,
        }.or_else(|| rooms.max_by_key(|(_, _, room)| room.count).map(|(g, r, _)| (g, r))).expect("副本里没有项目成员会话");
        let t = Instant::now();
        let room = &convs[open.0].rooms[open.1];
        let entries = Rc::new(store.entries(&room.conv, &room.agent));
        log(format!("load {} 条 {:.1}ms", entries.len(), t.elapsed().as_secs_f32() * 1000.0));
        let count = entries.len();
        let scroller = cx.new(|cx| MessageScrollerState::new(count, cx));
        let placeholder = format!("发消息给 {}…", room.name);
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder).submit_on_enter(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索会话或消息"));
        let thumbs = cx.new(|_| Thumbs(Default::default()));
        let subscriptions = vec![
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |_, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) { state.update(cx, |s, cx| s.set_value("", window, cx)); }
            }),
            cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| if matches!(event, InputEvent::Change) { cx.notify(); }),
        ];
        let (picture, mode, saved) = theme(&store);
        let veil = backdrop::veil_at(args.veil.unwrap_or(saved));
        // 按钮色 hsl(h 34% 64%)，取自背景图（accent.ts）；你的消息底 = color-mix(按钮色 20%, 白 .55)。
        let h = picture.as_ref().map(backdrop::hue).unwrap_or(248.0) / 360.0;
        let btn: Hsla = hsla(h, 0.34, 0.64, 1.0);
        let b = Rgba::from(btn);
        let mix = |c: f32| (c * 0.2 + 0.55 * 0.8) / 0.64;
        let btn_soft = Rgba { r: mix(b.r), g: mix(b.g), b: mix(b.b), a: 0.64 }.into();
        let version = TAURI_CONF.split("\"version\"").nth(1).and_then(|s| s.split('"').nth(1)).unwrap_or("").to_string().into();
        let brand = data::svg(BRAND).expect("brand.svg");
        Self {
            store, convs, open, expanded: Some(open.0), filter: Filter::All, entries, thumbs, scroller, input, search, sidebar_scroll: ScrollHandle::new(),
            picture, mode, veil, btn, btn_soft, backdrop: None, brand, version, started, first_frame: false, switching: None,
            scroll_to: args.scroll_to, autoscroll: args.autoscroll, switch_test: args.switch_test, auto: None, _subscriptions: subscriptions,
        }
    }

    fn open_room(&mut self, g: usize, r: usize, window: &mut Window, cx: &mut Context<Self>) {
        if (g, r) == self.open { return; }
        let t = Instant::now();
        self.open = (g, r);
        let room = &self.convs[g].rooms[r];
        self.entries = Rc::new(self.store.entries(&room.conv, &room.agent));
        let load = t.elapsed().as_secs_f32() * 1000.0;
        let n = self.entries.len();
        let placeholder = format!("发消息给 {}…", room.name);
        self.input.update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        self.scroller.update(cx, |s, cx| { s.reset(n, cx); s.scroll_to_end(cx); });
        self.switching = Some((t, load));
        cx.notify();
    }

    /// 侧栏和主区贴满窗口，背景连同两块的磨砂一起合成一张图；窗口尺寸或缩放变了才重算。
    // shortcut: 拖动改窗口大小时每次都同步重合成（约百毫秒），拖起来会顿；真做时改成停手后再合成、期间拉伸旧图。
    fn ensure_backdrop(&mut self, window: &mut Window) -> Arc<RenderImage> {
        let key = (window.viewport_size(), window.scale_factor());
        if let Some((k, img)) = &self.backdrop { if *k == key { return img.clone(); } }
        let t = Instant::now();
        let (vp, scale) = key;
        let (w, h) = (f32::from(vp.width), f32::from(vp.height));
        let full = backdrop::compose(self.picture.as_ref(), &self.mode, &self.veil, (w * scale) as u32, (h * scale) as u32, scale);
        let flat = backdrop::flat(&full, sidebar_width(w), scale, &self.veil, matches!(self.mode, Mode::Figure));
        if let Some((_, old)) = self.backdrop.take() { let _ = window.drop_image(old); }
        let img = render_image(flat);
        self.backdrop = Some((key, img.clone()));
        log(format!("backdrop {}x{} scale {scale} 合成 {:.1}ms", (w * scale) as u32, (h * scale) as u32, t.elapsed().as_secs_f32() * 1000.0));
        img
    }

    fn tick_autoscroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auto) = self.auto.as_mut() else { return };
        let now = Instant::now();
        if let Some(last) = auto.last { auto.frames.push((now - last).as_secs_f32() * 1000.0); }
        auto.last = Some(now);
        let n = self.entries.len();
        // 每帧挪一条：长消息平均几百 px，相当于很快的甩动；先到顶再回底，把每条都画一遍。
        if auto.up {
            if auto.ix == 0 { auto.up = false; log(format!("autoscroll 到顶 epoch {}", epoch_ms())); } else { auto.ix -= 1; }
        } else if auto.ix + 1 >= n {
            let mut f = std::mem::take(&mut auto.frames);
            f.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p = |q: f32| f[((f.len() as f32 * q) as usize).min(f.len() - 1)];
            let over = |ms: f32| f.iter().filter(|&&x| x > ms).count();
            log(format!("autoscroll 完 {} 帧 p50 {:.1} p95 {:.1} p99 {:.1} max {:.1}ms, >20ms {} 帧, >34ms {} 帧 epoch {}",
                f.len(), p(0.5), p(0.95), p(0.99), f[f.len() - 1], over(20.0), over(34.0), epoch_ms()));
            self.auto = None;
            self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
            return;
        } else { auto.ix += 1; }
        let ix = auto.ix;
        self.scroller.update(cx, |s, cx| { s.scroll_to_offset(ListOffset { item_ix: ix, offset_in_item: px(0.) }, cx); });
        window.request_animation_frame();
    }

    fn face(&mut self, agent: &str, size: f32, radius: f32, ring: f32) -> AnyElement { face(&self.store.face(agent), size, radius, ring) }

    // ---------- 侧栏 ----------
    fn sidebar(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_lowercase();
        let filter = self.filter;
        let visible: Vec<usize> = (0..self.convs.len()).filter(|&i| {
            let c = &self.convs[i];
            (filter == Filter::All || (filter == Filter::Direct) == c.direct) && (query.is_empty() || c.title.to_lowercase().contains(&query))
        }).collect();
        let items: Vec<AnyElement> = visible.into_iter().map(|i| self.conversation_row(i, cx)).collect();
        let brand_letters = |text: &str, size: f32, spacing: f32| div().flex().gap(px(spacing)).children(text.chars().map(move |c| div().text_size(px(size)).child(c.to_string())));
        div().w(px(width)).h_full().flex().flex_col().pt(px(16.)).px(px(12.)).border_r_1().border_color(rgba(LINE))
            // 顶部：logo、同席 / AGENT HUB、版本号、新建；这一块是拖动窗口的地方。
            .child(div().id("brand").flex().items_center().gap(px(10.)).pt(px(2.)).px(px(6.)).pb(px(16.)).window_control_area(WindowControlArea::Drag)
                .child(img(self.brand.clone()).size(px(34.)).flex_none())
                .child(div().flex().flex_col()
                    // 「同席」是 120° 的渐变字（#4f587f → #8a7cc0）：GPUI 文字不能填渐变，两个字各取渐变上的一段色。
                    .child(div().flex().gap(px(3.)).text_size(px(19.)).line_height(px(23.75)).font_weight(FontWeight::BOLD)
                        .child(div().text_color(rgb(0x5a6290)).child("同")).child(div().text_color(rgb(0x7f74b4)).child("席")))
                    .child(div().mt(px(6.)).text_color(rgb(0x898e94)).line_height(px(12.)).child(brand_letters("AGENT HUB", 8.5, 2.7))))
                .child(div().ml(px(10.)).px(px(5.)).py(px(3.)).rounded(px(5.)).text_size(px(11.)).text_color(rgb(0x8f949b)).child(self.version.clone()))
                .child(div().ml_auto().size(px(32.)).rounded(px(9.)).flex().items_center().justify_center().hover(|d| d.bg(rgba(0xffffff99))).child(icon("plus", 19., rgb(0x7f74b4)))))
            .child(div().h(px(37.)).flex().items_center().gap(px(7.)).px(px(10.)).rounded(px(12.)).bg(rgba(0xffffff59))
                .child(icon("search", 15., rgb(0x828891)))
                .child(div().flex_1().min_w_0().text_size(px(12.)).child(Input::new(&self.search).appearance(false).text_size(px(12.))))
                .child(div().text_size(px(8.)).font_family("Consolas").text_color(rgb(0x9298a0)).child("Ctrl K")))
            .child(div().mt(px(8.)).p(px(3.)).gap(px(3.)).rounded(px(11.)).flex()
                .children([(Filter::All, "全部"), (Filter::Direct, "私聊"), (Filter::Group, "群聊")].into_iter().map(|(f, label)| {
                    let on = self.filter == f;
                    div().id(label).flex_1().h(px(25.)).rounded(px(8.)).flex().items_center().justify_center().text_size(px(12.)).cursor_pointer()
                        .text_color(if on { rgb(0x4b5373) } else { rgb(0x797f88) }).when(on, |d| d.bg(self.btn.opacity(0.14)))
                        .on_click(cx.listener(move |this, _, _, cx| { this.filter = f; cx.notify(); })).child(label)
                })))
            .child(div().mt(px(18.)).mx(px(6.)).mb(px(8.)).flex().items_center().text_size(px(12.)).text_color(rgb(0x8d949e)).line_height(px(17.))
                .child(brand_letters("最近会话", 12., 0.6))
                .child(div().ml_auto().flex().items_center().gap(px(4.)).px(px(6.)).text_size(px(10.)).child(icon("archive", 13., rgb(0x8d949e))).child("归档")))
            .child(div().id("conversations").track_scroll(&self.sidebar_scroll).flex_1().min_h_0().overflow_y_scroll().mx(px(-7.)).px(px(7.)).pt(px(4.)).pb(px(16.)).children(items))
            // 底部：成员与服务、主题背景。
            .child(div().mx(px(-12.)).px(px(12.)).pt(px(10.)).pb(px(12.)).border_t_1().border_color(rgba(LINE)).flex().gap(px(6.))
                .child(div().flex_1().h(px(37.)).flex().items_center().gap(px(10.)).px(px(10.)).rounded(px(12.)).text_size(px(12.)).hover(|d| d.bg(rgba(0xffffff8c)))
                    .child(icon("settings", 19., rgba(INK))).child("成员与服务")
                    .child(div().ml_auto().px(px(6.)).py(px(2.)).rounded(px(5.)).bg(rgba(0xffffff99)).text_size(px(10.)).line_height(px(15.)).text_color(rgb(0x7f8996)).child("7")))
                .child(div().size(px(38.)).rounded(px(12.)).flex().items_center().justify_center().hover(|d| d.bg(rgba(0xffffff8c))).child(icon("palette", 19., rgb(0x6c6aa8)))))
    }

    fn conversation_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let (expanded, active_group) = (self.expanded == Some(i), self.open.0 == i);
        let c = &self.convs[i];
        let (direct, members, rooms_len) = (c.direct, c.members.clone(), c.rooms.len());
        let (title, preview, time, id, inquiries) = (c.title.clone(), c.preview.clone(), c.time.clone(), c.id.clone(), c.inquiries);
        let avatar = if let Some(f) = self.store.conversation_face(&id) { face(&f, 35., 11., 0.) }
            else if direct { members.first().map(|m| self.face(m, 35., 11., 1.5)).unwrap_or_else(|| div().into_any_element()) }
            else if members.len() >= 2 {
                // 没自定头像的群：前两位成员的头像叠在一起（groupFace）。
                let (a, b) = (self.face(&members[0], 23.8, 7.14, 2.), self.face(&members[1], 23.8, 7.14, 2.));
                div().size(px(35.)).flex_none().relative().child(div().absolute().top_0().left_0().child(a)).child(div().absolute().top(px(11.2)).left(px(11.2)).child(b)).into_any_element()
            } else { div().size(px(35.)).flex_none().rounded(px(11.)).bg(rgba(0xffffffb3)).flex().items_center().justify_center().child(icon("group", 18., rgb(0x636c79))).into_any_element() };
        let row = div().id(("conv", i)).relative().h(px(60.)).mb(px(1.)).flex().items_center().gap(px(9.)).pl(px(9.)).pr(px(if active_group { 10. } else { 9. })).rounded(px(12.)).cursor_pointer()
            .when(active_group, |d| d.bg(self.btn.opacity(0.14)).child(div().absolute().left_0().top(px(13.)).w(px(3.)).h(px(32.)).rounded(px(3.)).bg(self.btn)))
            .when(!active_group, |d| d.hover(|d| d.bg(rgba(0xffffff66))))
            .child(avatar)
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().text_size(px(13.)).line_height(px(19.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).truncate().child(title))
                .child(div().mt(px(6.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x8b90a8)).truncate().child(preview)))
            // 右侧：协作问答角标（展开时不显示）+ 最后一条的时间，没有消息时是一个小灰点；展开的项目群这里让给展开钮。
            .when(!expanded, |d| d.child(div().flex_none().flex().flex_col().items_end().gap(px(5.)).text_size(px(12.)).text_color(rgb(0x98a0ab))
                .when(inquiries > 0, |d| d.child(div().px(px(6.)).rounded_full().bg(rgba(0xb5873a21)).text_size(px(11.)).line_height(px(17.)).text_color(rgb(0xb5873a)).child(format!("{inquiries} 问"))))
                .child(match time {
                    Some(t) => div().child(t),
                    None => div().size(px(4.)).rounded_full().bg(rgb(0xb4b9c1)),
                })))
            // 项目群右侧的展开钮：收起时平常看不见（opacity 0，悬停才出来），展开时是淡紫圆底、箭头朝下。
            .when(rooms_len > 0, |d| d.child(div().id(("expand", i)).absolute().right(px(7.)).top(px(18.)).size(px(24.)).rounded_full().flex().items_center().justify_center()
                .when(expanded, |d| d.bg(rgba(0xa598d824)).child(icon("chevron", 14., rgba(ACCENT2)).with_transformation(Transformation::rotate(percentage(0.25)))))
                .when(!expanded, |d| d.opacity(0.).hover(|d| d.opacity(1.).bg(rgba(0xffffffe6))).child(icon("chevron", 14., rgba(ACCENT2))))
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.expanded = if this.expanded == Some(i) { None } else { Some(i) }; cx.notify(); }))));
        // shortcut: 点私聊、群聊卡片本身在网页里会打开私聊页 / 团队对话页，这两页小样没迁，只有项目群能展开切换成员会话。
        let row = row.on_click(cx.listener(move |this, _, _, cx| if rooms_len > 0 { this.expanded = Some(i); cx.notify(); }));
        if !expanded { return div().child(row).into_any_element(); }
        let leader = self.store.leader();
        let module = |icon_text: &'static str, label: String| div().h(px(32.)).flex().items_center().gap(px(7.)).px(px(7.)).rounded(px(8.)).text_size(px(12.)).text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffff73)))
            .child(div().size(px(19.)).rounded(px(6.)).bg(rgba(0xffffff99)).flex().items_center().justify_center().text_size(px(13.)).text_color(rgba(ACCENT2)).child(icon_text)).child(label);
        let mut kids: Vec<AnyElement> = vec![
            module("☷", "团队对话".into()).into_any_element(), module("?", "协作问答".into()).into_any_element(), module("⇄", format!("{leader} 任务")).into_any_element(),
        ];
        let rooms: Vec<(String, SharedString, bool)> = self.convs[i].rooms.iter().map(|r| (r.agent.clone(), r.name.clone(), r.busy)).collect();
        for (r, (agent, name, busy)) in rooms.into_iter().enumerate() {
            let on = self.open == (i, r);
            let avatar = self.face(&agent, 19., 6., 1.5);
            kids.push(div().id(("room", i * 100 + r)).h(px(32.)).flex().items_center().gap(px(7.)).px(px(7.)).rounded(px(8.)).text_size(px(12.)).cursor_pointer()
                .when(on, |d| d.bg(self.btn.opacity(0.14)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)))
                .when(!on, |d| d.text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffff73))))
                .on_click(cx.listener(move |this, _, window, cx| this.open_room(i, r, window, cx)))
                .child(avatar).child(name)
                // 成员正在这条会话里干活：按钮色小圆点 + 一圈淡光（project-active-dot）。
                .when(busy, |d| d.child(div().ml_auto().mr(px(3.)).size(px(12.)).rounded_full().bg(rgba(0xa598d840)).flex().items_center().justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(self.btn))))
                .into_any_element());
        }
        div().mb(px(5.)).child(row)
            .child(div().mt(px(3.)).mb(px(4.)).ml(px(32.)).pl(px(9.)).border_l_1().border_color(rgba(0xa598d859)).flex().flex_col().gap(px(2.)).children(kids))
            .into_any_element()
    }

    // ---------- 主区：项目成员会话 ----------
    fn main_area(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = f32::from(window.viewport_size().width) <= 980.0;
        let (g, r) = self.open;
        let (agent, name, busy) = { let room = &self.convs[g].rooms[r]; (room.agent.clone(), room.name.clone(), room.busy) };
        let project = self.convs[g].project.clone();
        let avatar = self.face(&agent, 35., 11., 1.5);
        let header = div().id("chat-header").h(px(68.)).flex_none().flex().items_center().gap(px(14.)).pl(px(if narrow { 18. } else { 24. })).pr(px(184.))
            .border_b_1().border_color(rgba(LINE)).window_control_area(WindowControlArea::Drag)
            .child(div().flex().items_center().gap(px(13.)).flex_1().min_w_0().child(avatar)
                .child(div().flex().flex_col().min_w_0()
                    .child(div().text_size(px(17.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).truncate().child(name.clone()))
                    .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x666d8c)).child(format!("{project} · 专属会话")))))
            .child(div().flex().items_center().gap(px(8.))
                // 「已连接」在窗口宽 ≤980 时隐藏（theme.css @media max-width 980）。
                .when(!narrow, |d| d.child(div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(rgb(0x666d8c))
                    .child(div().size(px(7.)).rounded_full().bg(rgb(0x4a9f7b))).child("已连接")))
                .child(div().h(px(32.)).px(px(12.)).rounded(px(8.)).flex().items_center().text_size(px(11.)).text_color(rgb(0x5d6788)).hover(|d| d.bg(rgba(0xffffff8c))).child("团队对话")));
        let text_button = |label: &'static str| div().px(px(10.)).py(px(3.)).rounded(px(8.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x666d8c)).hover(|d| d.bg(rgba(0xffffff8c))).child(label);
        let heading = div().h(px(36.)).flex_none().flex().items_center().gap(px(12.)).px(px(2.)).pt(px(4.)).pb(px(8.)).border_b_1().border_color(rgba(LINE))
            .child(div().text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x7f86a3)).child("本项目会话 · 模型由项目成员配置统一管理"))
            .child(div().flex_1()).child(text_button("在 CLI 中打开"))
            .when(busy, |d| d.child(div().flex_1()).child(div().flex().items_center().gap(px(6.)).px(px(10.)).py(px(3.)).rounded(px(8.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0xb4473a))
                .child(div().size(px(8.)).rounded(px(2.)).bg(rgb(0xb4473a))).child("停止")));
        let entries = self.entries.clone();
        let (btn_soft, total, thumbs) = (self.btn_soft, entries.len(), self.thumbs.clone());
        let list = MessageScroller::new("transcript", self.scroller.clone(), move |ix, _, cx| entry(&entries[ix], ix == 0, ix + 1 == total, btn_soft, &thumbs, cx))
            .with_jump_button_label("回到最新 ↓").flex_1().min_h_0();
        let composer = div().flex_none().border_t_1().border_color(rgba(LINE)).px(px(24.)).pt(px(12.)).pb(px(14.)).flex().flex_col().gap(px(8.)).mx(px(-20.)).mt(px(6.))
            .child(div().h(px(50.4)).text_size(px(14.)).line_height(px(25.2)).text_color(rgb(0x424f61)).child(Textarea::new(&self.input).appearance(false).h(px(50.4))))
            .child(div().h(px(37.)).flex().items_center().gap(px(12.))
                .child(div().size(px(30.)).mr(px(2.)).rounded(px(8.)).flex().items_center().justify_center().text_size(px(14.)).text_color(rgb(0x6c6aa8)).hover(|d| d.bg(rgba(0xffffffb3))).child("＋"))
                .child(div().flex_1())
                .child(div().id("send").h(px(37.)).px(px(16.)).rounded(px(11.)).flex().items_center().gap(px(9.)).bg(self.btn).text_size(px(12.5)).text_color(white()).cursor_pointer()
                    .hover(|d| d.bg(hsla(self.btn.h, 0.34, 0.58, 1.)))
                    .on_click(cx.listener(|this, _, window, cx| this.input.update(cx, |s, cx| s.set_value("", window, cx))))
                    .child("发送").child(icon("arrow", 15., white()))));
        div().flex_1().min_w_0().h_full().flex().flex_col().text_color(rgba(INK))
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().px(px(20.)).pt(px(12.)).pb(px(14.)).child(heading).child(list).child(composer))
    }
}

/// 一圈「描边」：网页里是 box-shadow 0 0 0 Npx，GPUI 用扩散半径为 N 的零模糊阴影。
fn ring(color: Hsla, width: f32) -> BoxShadow { BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(width), inset: false } }

/// 头像：图片铺满、原生标志垫白底、纯色写首字；外圈一道白边 + 淡紫投影（avatar 的 box-shadow）。
fn face(f: &Face, size: f32, radius: f32, ring_w: f32) -> AnyElement {
    let shadow = if ring_w > 0. {
        let mut s = vec![ring(rgba(0xfffffff2).into(), ring_w)];
        if ring_w < 2. { s.push(BoxShadow { color: rgba(0x7e74be47).into(), offset: point(px(0.), px(3.)), blur_radius: px(10.), spread_radius: px(0.), inset: false }); }
        s
    } else { Vec::new() };
    let base = div().size(px(size)).flex_none().rounded(px(radius)).shadow(shadow);
    match f {
        Face::Image(i) => base.child(img(i.clone()).size(px(size)).rounded(px(radius))).into_any_element(),
        Face::Tile(i) => base.bg(white()).flex().items_center().justify_center().child(img(i.clone()).size(px(size * 40. / 64.))).into_any_element(),
        Face::Color(c, letter) => base.bg(rgba(*c)).flex().items_center().justify_center().text_size(px(size * 0.48)).font_weight(FontWeight::SEMIBOLD).text_color(white()).child(letter.clone()).into_any_element(),
        Face::Letter(letter) => base.bg(rgba(0xffffffcc)).flex().items_center().justify_center().text_size(px(size * 0.48)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x636c79)).child(letter.clone()).into_any_element(),
    }
}

/// 一条会话记录（agent_transcript.ts 的 agent-transcript-entry）：成员回复铺满整行、不套气泡；你的消息靠右、按钮色淡底；
/// 同席或主脑发给成员的（派活、交回）是一层淡白底。条目间距 28，列表内边距 20 6 24。
fn entry(e: &Entry, first: bool, last: bool, btn_soft: Hsla, thumbs: &Entity<Thumbs>, cx: &mut App) -> impl IntoElement {
    let meta = div().flex().items_center().gap(px(12.)).mb(px(10.)).text_size(px(12.)).line_height(px(17.))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x4b5373)).child(e.label.clone()))
        .child(div().text_color(rgb(0x7f86a3)).child(e.time.clone()))
        .when(!e.live.is_empty(), |d| d.child(div().ml_auto().text_color(rgb(0x718aa6)).child(e.live)));
    let attachments = (!e.attachments.is_empty()).then(|| div().my(px(8.)).flex().flex_wrap().gap(px(8.)).children(e.attachments.iter().map(|a| {
        div().max_w(px(260.)).flex().items_center().gap(px(8.)).px(px(9.)).py(px(6.)).rounded(px(9.)).border_1().border_color(rgb(0xe2e7ee)).bg(rgb(0xf7f9fc)).text_color(rgb(0x617189))
            .child(match (a.image, a.image.then(|| thumb(thumbs, &a.path, cx)).flatten()) {
                (true, Some(t)) => img(t).size(px(34.)).rounded(px(4.)).object_fit(ObjectFit::Contain).into_any_element(),
                (true, None) => div().size(px(34.)).into_any_element(),
                _ => div().child("▤").into_any_element(),
            })
            .child(div().min_w_0().truncate().text_size(px(14.)).child(a.name.clone()))
            .child(div().text_size(px(10.)).text_color(rgb(0x95a1b2)).child(format!("{} KB", a.kb)))
    })));
    let body = if e.own {
        div().text_size(px(14.)).line_height(px(25.9)).text_color(rgb(0x3f4762)).child(e.body.clone()).into_any_element()
    } else if e.agent {
        md::render(&md::parse(&e.body), e.seq as u64, 15., 28.5, rgb(0x363d55).into()).into_any_element()
    } else {
        md::render(&md::parse(&e.body), e.seq as u64, 14., 25.9, rgb(0x363d55).into()).into_any_element()
    };
    let card = div().flex().flex_col().min_w_0().child(meta)
        .when(e.thought, |d| d.child(div().mb(px(14.)).flex().child(div().flex().gap(px(6.)).px(px(8.)).py(px(2.)).rounded_full().bg(rgba(0xffffff61)).text_size(px(12.)).text_color(rgb(0x8993a2)).child("›").child("已思考"))))
        .when(!e.body.is_empty(), |d| d.child(body))
        .children(attachments)
        .when(e.share, |d| d.child(div().mt(px(10.)).text_size(px(12.)).line_height(px(17.)).text_color(rgb(0x7f86a3)).child("分享到团队")));
    let card = if e.own {
        card.max_w(relative(0.78)).px(px(16.)).py(px(10.)).rounded(px(12.)).bg(btn_soft)
    } else if e.agent { card.w_full().px(px(2.)) } else {
        card.w_full().px(px(16.)).py(px(11.)).rounded(px(12.)).bg(rgba(0xffffff4d))
    };
    div().w_full().px(px(6.)).pt(px(if first { 20. } else { 0. })).pb(px(if last { 24. } else { 28. })).flex().flex_col()
        .when(e.own, |d| d.items_end()).child(card)
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = self.ensure_backdrop(window);
        if !self.first_frame {
            self.first_frame = true;
            let started = self.started;
            log(format!("首次 render 开始 {:.1}ms", started.elapsed().as_secs_f32() * 1000.0));
            let (target, auto, n, switch_test) = (self.scroll_to, self.autoscroll, self.entries.len(), self.switch_test);
            // 侧栏滚到打开的那个项目群（网页切会话时也会把选中项滚进视野）。
            // 网页会记住侧栏滚到哪；小样没有这份状态，就滚到能看见展开的项目群、下面再露两条（和用户那张截图的位置一样）。
            let (handle, group) = (self.sidebar_scroll.clone(), (self.open.0 + 2).min(self.convs.len() - 1));
            window.on_next_frame(move |_, _| handle.scroll_to_item(group));
            window.on_next_frame(move |_, _| log(format!("首帧画完（下一帧开始）{:.1}ms epoch {}", started.elapsed().as_secs_f32() * 1000.0, epoch_ms())));
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(ix) = target { this.scroller.update(cx, |s, cx| { s.scroll_to_item(ix, cx); }); }
                    if auto { this.auto = Some(Auto { up: true, ix: n.saturating_sub(1), last: None, frames: Vec::new() }); log(format!("autoscroll 开始 epoch {}", epoch_ms())); }
                    cx.notify();
                });
                // 切换测试：在各项目群的成员会话里按消息数挑几条来回切，每次隔 1.5 秒（和点侧栏走同一个 open_room）。
                if switch_test {
                    let order = this.update(cx, |this, _| {
                        let mut all: Vec<(usize, usize, usize)> = this.convs.iter().enumerate().flat_map(|(g, c)| c.rooms.iter().enumerate().map(move |(r, room)| (g, r, room.count))).collect();
                        all.sort_by_key(|x| std::cmp::Reverse(x.2));
                        let big = (all[0].0, all[0].1);
                        let at = |k: usize| (all[k].0, all[k].1);
                        vec![at(1), big, at(2), big, at(all.len() / 2), big]
                    }).unwrap_or_default();
                    for (g, r) in order {
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        let _ = this.update_in(cx, |this, window, cx| { this.expanded = Some(g); this.open_room(g, r, window, cx) });
                    }
                }
            }).detach();
        }
        if let Some((t, load)) = self.switching.take() {
            let n = self.entries.len();
            window.on_next_frame(move |_, _| log(format!("切换 {n} 条：读库 {load:.1}ms，到下一帧 {:.1}ms", t.elapsed().as_secs_f32() * 1000.0)));
        }
        self.tick_autoscroll(window, cx);

        let vp = window.viewport_size();
        let side_w = sidebar_width(f32::from(vp.width));
        let window_button = |id: &'static str, glyph: &'static str| div().id(id).size(px(32.)).rounded(px(8.)).flex().items_center().justify_center()
            // □ × 用 Noto Sans SC 会是全角大方块；Chromium 实际落到了 Segoe UI 上，这里也指定它。
            .font_family("Segoe UI").text_size(px(15.)).text_color(rgb(0x666d8c)).hover(|d| d.bg(rgba(0xffffff8c))).child(glyph);
        div().size_full().relative().font_family(SANS).text_size(px(14.)).text_color(rgba(INK))
            .child(img(bg).absolute().top_0().left_0().w(vp.width).h(vp.height))
            .child(div().absolute().top_0().left_0().size_full().flex().child(self.sidebar(side_w, cx)).child(self.main_area(window, cx)))
            // 窗口按钮：和会话头同一行、贴主区右上角（HUD、最小化、最大化、退出）。
            .child(div().absolute().top(px(18.)).right(px(12.)).flex().gap(px(2.))
                .child(window_button("hud", "▣"))
                .child(window_button("min", "−").on_click(|_, window, _| window.minimize_window()))
                .child(window_button("max", "□").on_click(|_, window, _| window.zoom_window()))
                .child(window_button("close", "×").on_click(|_, _, cx| cx.quit())))
    }
}

fn main() {
    let started = Instant::now();
    log(format!("---- 启动 epoch {}", epoch_ms()));
    std::panic::set_hook(Box::new(|info| log(format!("panic: {info}\n{}", std::backtrace::Backtrace::force_capture()))));
    let args = args();
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        let theme = Theme::global_mut(cx);
        theme.font_family = SANS.into();
        theme.font_size = px(14.);
        // 输入框占位字的颜色（gpui-kit 全局只有这一个）：取输入区的 #a2acba，侧栏搜索框网页里是 #989ca2。
        theme.colors.muted_foreground = rgb(0xa2acba).into();
        // 用户截图是约 965×818（@125%）的窗口裁出来的；这台屏幕逻辑宽只有 960，取 960×818。
        let bounds = Bounds::centered(None, size(px(960.), px(818.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // 不要系统标题栏：同席自己画窗口按钮，顶部（logo 一块、会话头）拖动窗口。
            titlebar: Some(TitlebarOptions { title: Some("同席".into()), appears_transparent: true, ..Default::default() }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| Sample::new(args, started, window, cx))).detach();
        cx.on_window_closed(|cx, _| { if cx.windows().is_empty() { cx.quit(); } }).detach();
    });
}
