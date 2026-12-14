//! 同席 GPUI 小样：会话列表 + 聊天区，只读打开正式库的副本，量观感、内存、长会话滚动和中文输入法。
//! 不碰后端，不写库。用法：tongxi-gpui-sample.exe [--db 路径] [--veil 0-100] [--scroll-to 条号] [--autoscroll]
#![windows_subsystem = "windows"]

mod backdrop;

use std::{rc::Rc, sync::Arc, time::{Duration, Instant, SystemTime}};

use backdrop::{Mode, Rect, Veil};
use gpui_kit::component::{
    input::{InputEvent, Textarea, TextareaState},
    message_scroller::{MessageScroller, MessageScrollerState},
    text::TextView,
    Theme,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use image::RgbaImage;

const DEFAULT_DB: &str = r"D:\AI\tongxi\_tmp\gpui\hub-copy.db";
const LOG: &str = r"D:\AI\tongxi\_tmp\gpui\sample.log";
const BUILTIN_THEMES: &str = r"D:\AI\tongxi\src\assets\themes";
const MARGIN: f32 = 12.0;
const SIDEBAR: f32 = 252.0;

// 同席 token（src/theme.css）
const INK: u32 = 0x394057ff;
const FAINT: u32 = 0x7f86a3ff;
const MUTED: u32 = 0x666d8cff;

fn log(line: String) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(LOG) {
        let _ = writeln!(f, "{line}");
    }
}

fn epoch_ms() -> u128 { SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() }

struct Args { db: String, veil: Option<f32>, scroll_to: Option<usize>, autoscroll: bool, switch_test: bool }

fn args() -> Args {
    let mut a = Args { db: DEFAULT_DB.into(), veil: None, scroll_to: None, autoscroll: false, switch_test: false };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--db" => a.db = it.next().expect("--db 路径"),
            "--veil" => a.veil = it.next().and_then(|v| v.parse().ok()),
            "--scroll-to" => a.scroll_to = it.next().and_then(|v| v.parse().ok()),
            "--autoscroll" => a.autoscroll = true,
            "--switch-test" => a.switch_test = true,
            _ => {}
        }
    }
    a
}

struct Conv { id: String, title: SharedString, last: SharedString, count: usize }
struct Msg { seq: i64, name: SharedString, time: SharedString, body: SharedString, user: bool }

fn when(ms: i64) -> SharedString {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map(|t| t.format("%m-%d %H:%M").to_string()).unwrap_or_default().into()
}

/// 成员 id → 显示名：claude-win-brain → Claude · 主脑，dsh-win-2 → DSH 2。
fn display(sender: &str) -> String {
    match sender {
        "user" => return "我".into(),
        "hub" => return "同席".into(),
        _ => {}
    }
    let base = match sender.split('-').next().unwrap_or(sender) {
        "claude" => "Claude", "codex" => "Codex", "dsh" => "DSH", "hermes" => "Hermes",
        "antigravity" => "Antigravity", "albion" => "阿尔比恩", other => other,
    };
    let tail = sender.rsplit('-').next().unwrap_or("");
    if tail == "brain" { format!("{base} · 主脑") } else if tail.parse::<u32>().is_ok() { format!("{base} {tail}") } else { base.into() }
}

fn conversations(db: &rusqlite::Connection) -> Vec<Conv> {
    let mut q = db.prepare(
        "select c.id, c.title, coalesce(max(m.created_at), c.updated_at), count(m.sequence)
         from conversations c left join messages m on m.conversation_id = c.id
         where c.archived = 0 group by c.id order by 3 desc").unwrap();
    q.query_map([], |r| Ok(Conv { id: r.get(0)?, title: r.get::<_, String>(1)?.into(), last: when(r.get(2)?), count: r.get::<_, i64>(3)? as usize }))
        .unwrap().filter_map(Result::ok).collect()
}

fn messages(db: &rusqlite::Connection, id: &str) -> Vec<Msg> {
    let mut q = db.prepare("select sequence, sender_id, content, created_at from messages where conversation_id = ? order by sequence").unwrap();
    q.query_map([id], |r| {
        let sender: String = r.get(1)?;
        Ok(Msg { seq: r.get(0)?, name: display(&sender).into(), time: when(r.get(3)?), body: r.get::<_, String>(2)?.into(), user: sender == "user" })
    }).unwrap().filter_map(Result::ok).collect()
}

/// 当前主题：copy_db.py 从 WebView 的 localStorage 抄进副本 metadata 的 gpui_sample_theme；没有就用内置晨雾。
fn theme(db: &rusqlite::Connection) -> (Option<RgbaImage>, Mode, f32) {
    let saved: Option<String> = db.query_row("select value from metadata where key = 'gpui_sample_theme'", [], |r| r.get(0)).ok();
    let saved: serde_json::Value = saved.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let id = saved["id"].as_str().unwrap_or("chenwu").to_string();
    let veil = saved["veil"].as_f64().unwrap_or(50.0) as f32;
    if let Some(custom) = id.strip_prefix("custom:") {
        let row: Option<(String, String)> = db.query_row("select image, mode from backgrounds where id = ?", [custom], |r| Ok((r.get(0)?, r.get(1)?))).ok();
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

struct Backdrop { key: (Size<Pixels>, f32), images: [Arc<RenderImage>; 3] }

struct Auto { up: bool, ix: usize, last: Option<Instant>, frames: Vec<f32> }

struct Sample {
    db: rusqlite::Connection,
    convs: Vec<Conv>,
    selected: usize,
    msgs: Rc<Vec<Msg>>,
    scroller: Entity<MessageScrollerState>,
    input: Entity<TextareaState>,
    picture: Option<RgbaImage>,
    mode: Mode,
    veil: Veil,
    backdrop: Option<Backdrop>,
    started: Instant,
    first_frame: bool,
    switching: Option<(Instant, f32)>,
    scroll_to: Option<usize>,
    autoscroll: bool,
    switch_test: bool,
    auto: Option<Auto>,
    _subscription: Subscription,
}

fn rects(vp: Size<Pixels>) -> (Rect, Rect) {
    let (w, h) = (f32::from(vp.width), f32::from(vp.height));
    (
        Rect { x: MARGIN, y: MARGIN, w: SIDEBAR, h: h - MARGIN * 2.0 },
        Rect { x: MARGIN * 2.0 + SIDEBAR, y: MARGIN, w: w - SIDEBAR - MARGIN * 3.0, h: h - MARGIN * 2.0 },
    )
}

impl Sample {
    fn new(args: Args, started: Instant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let db = rusqlite::Connection::open_with_flags(&args.db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).expect("打不开库副本");
        let convs = conversations(&db);
        let selected = convs.iter().enumerate().max_by_key(|(_, c)| c.count).map(|(i, _)| i).unwrap_or(0);
        let t = Instant::now();
        let msgs = Rc::new(convs.get(selected).map(|c| messages(&db, &c.id)).unwrap_or_default());
        log(format!("load {} 条 {:.1}ms", msgs.len(), t.elapsed().as_secs_f32() * 1000.0));
        let count = msgs.len();
        let scroller = cx.new(|cx| MessageScrollerState::new(count, cx));
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder("输入消息…（小样：回车只清空，不发送）").submit_on_enter(true));
        let _subscription = cx.subscribe_in(&input, window, |_, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                state.update(cx, |s, cx| s.set_value("", window, cx));
            }
        });
        let (picture, mode, saved) = theme(&db);
        let veil = backdrop::veil_at(args.veil.unwrap_or(saved));
        Self {
            db, convs, selected, msgs, scroller, input, picture, mode, veil, backdrop: None, started, first_frame: false,
            switching: None, scroll_to: args.scroll_to, autoscroll: args.autoscroll, switch_test: args.switch_test, auto: None, _subscription,
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix == self.selected { return; }
        let t = Instant::now();
        self.selected = ix;
        self.msgs = Rc::new(messages(&self.db, &self.convs[ix].id));
        let load = t.elapsed().as_secs_f32() * 1000.0;
        let n = self.msgs.len();
        self.scroller.update(cx, |s, cx| { s.reset(n, cx); s.scroll_to_end(cx); });
        self.switching = Some((t, load));
        cx.notify();
    }

    /// 窗口尺寸或缩放变了就重新合成背景和三块面板底图。
    // shortcut: 拖动改窗口大小时每次都同步重合成（几十毫秒），拖起来会顿；真做时改成停手后再合成、期间拉伸旧图。
    fn ensure_backdrop(&mut self, window: &mut Window) {
        let key = (window.viewport_size(), window.scale_factor());
        if self.backdrop.as_ref().is_some_and(|b| b.key == key) { return; }
        let t = Instant::now();
        let (vp, scale) = key;
        let (pw, ph) = ((f32::from(vp.width) * scale) as u32, (f32::from(vp.height) * scale) as u32);
        let full = backdrop::compose(self.picture.as_ref(), &self.mode, &self.veil, pw, ph, scale);
        let (side, main) = rects(vp);
        let v = &self.veil;
        // 侧栏留底线：白底至少 .32、磨砂至少 8px；立绘主题主面板白底横向渐淡、磨砂 .67 倍（theme.css @media min-width 601）。
        let side_img = backdrop::panel(&full, side, scale, v.blur.max(8.0), [v.panel.max(0.32); 3]);
        let a = if matches!(self.mode, Mode::Figure) { [v.panel, v.panel * 0.77, v.panel * 0.38] } else { [v.panel; 3] };
        let main_img = backdrop::panel(&full, main, scale, v.blur * 0.67, a);
        if let Some(old) = self.backdrop.take() {
            for img in old.images { let _ = window.drop_image(img); }
        }
        self.backdrop = Some(Backdrop { key, images: [render_image(full), render_image(side_img), render_image(main_img)] });
        log(format!("backdrop {}x{} scale {scale} 合成 {:.1}ms", pw, ph, t.elapsed().as_secs_f32() * 1000.0));
    }

    fn tick_autoscroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(auto) = self.auto.as_mut() else { return };
        let now = Instant::now();
        if let Some(last) = auto.last { auto.frames.push((now - last).as_secs_f32() * 1000.0); }
        auto.last = Some(now);
        let n = self.msgs.len();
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

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.convs.iter().enumerate().map(|(i, c)| {
            let selected = i == self.selected;
            div().id(("conv", i)).px(px(12.)).py(px(8.)).mx(px(8.)).rounded(px(12.)).cursor_pointer()
                .when(selected, |d| d.bg(rgba(0xffffff9c)).shadow(vec![BoxShadow { color: rgba(0x5a609612).into(), offset: point(px(0.), px(2.)), blur_radius: px(8.), spread_radius: px(0.), inset: false }]))
                .when(!selected, |d| d.hover(|d| d.bg(rgba(0xffffff59))))
                .on_click(cx.listener(move |this, _, _, cx| this.select(i, cx)))
                .child(div().text_size(px(13.)).text_color(rgba(INK)).truncate().child(c.title.clone()))
                .child(div().flex().justify_between().text_size(px(11.)).text_color(rgba(FAINT))
                    .child(c.last.clone()).child(format!("{} 条", c.count)))
        });
        div().size_full().flex().flex_col().py(px(14.))
            .child(div().px(px(20.)).pb(px(10.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("同席"))
            .child(div().px(px(20.)).pb(px(6.)).text_size(px(11.)).text_color(rgba(FAINT)).child(format!("会话 · {}", self.convs.len())))
            .child(div().id("convs").flex_1().overflow_y_scroll().flex().flex_col().gap(px(2.)).children(items))
    }

    fn chat(&self) -> impl IntoElement {
        let msgs = self.msgs.clone();
        let conv = self.convs.get(self.selected);
        let header = div().px(px(24.)).py(px(14.)).flex().items_baseline().gap(px(10.))
            .border_b_1().border_color(rgba(0x767eac24))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(conv.map(|c| c.title.clone()).unwrap_or_default()))
            .child(div().text_size(px(12.)).text_color(rgba(FAINT)).child(format!("{} 条消息", msgs.len())));
        let list = MessageScroller::new("messages", self.scroller.clone(), move |ix, _, _| bubble(&msgs[ix]))
            .with_jump_button_label("回到最新").flex_1().min_h_0();
        let composer = div().mx(px(18.)).mb(px(16.)).mt(px(6.)).px(px(12.)).py(px(8.)).rounded(px(12.))
            .bg(rgba(0xffffffd9)).border_1().border_color(rgba(0x767eac26))
            .child(Textarea::new(&self.input).appearance(false).h(px(66.)))
            .child(div().text_size(px(11.)).text_color(rgba(FAINT)).child("Enter 清空 · Shift+Enter 换行 · 小样不发送"));
        div().size_full().flex().flex_col().child(header).child(div().flex_1().min_h_0().flex().flex_col().px(px(8.)).child(list)).child(composer)
    }
}

fn bubble(m: &Msg) -> impl IntoElement {
    let user = m.user;
    let head = div().flex().gap(px(8.)).mb(px(5.)).text_size(px(12.)).text_color(rgba(FAINT))
        .child(div().text_color(rgba(MUTED)).child(m.name.clone())).child(m.time.clone());
    let body = TextView::markdown(ElementId::NamedInteger("m".into(), m.seq as u64), m.body.clone()).selectable(true);
    // 用户气泡：淡紫到冰蓝的渐变、右上角小圆角；成员：半透明白、左上角小圆角（theme.css .bubble / .agent-message .bubble）。
    let b = div().max_w(relative(0.9)).px(px(14.)).py(px(10.)).border_1().text_size(px(13.)).line_height(rems(1.75))
        .shadow(vec![BoxShadow { color: rgba(0x6e68b40d).into(), offset: point(px(0.), px(2.)), blur_radius: px(10.), spread_radius: px(0.), inset: false }]);
    let b = if user {
        b.rounded_tl(px(16.)).rounded_tr(px(4.)).rounded_b(px(16.)).border_color(rgba(0xffffff99)).text_color(rgba(0x3f4762ff))
            .bg(linear_gradient(135., linear_color_stop(rgba(0xe5e0fa94), 0.), linear_color_stop(rgba(0xdbe9f994), 1.)))
    } else {
        b.rounded_tl(px(4.)).rounded_tr(px(16.)).rounded_b(px(16.)).border_color(rgba(0xffffffb8)).text_color(rgba(0x39404fff)).bg(rgba(0xffffff70))
    };
    div().w_full().px(px(16.)).pb(px(20.)).pt(px(4.)).flex().flex_col().when(user, |d| d.items_end()).when(!user, |d| d.items_start())
        .child(head).child(b.child(body))
}

/// 一块玻璃：底下是预先糊好、铺好白的那块背景，上面一道白描边，外面一圈淡紫灰投影。
fn glass(r: Rect, image: Arc<RenderImage>, content: impl IntoElement) -> impl IntoElement {
    let radius = px(18.);
    div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).rounded(radius)
        .shadow(vec![BoxShadow { color: rgba(0x56609620).into(), offset: point(px(0.), px(14.)), blur_radius: px(44.), spread_radius: px(0.), inset: false }])
        .child(img(image).absolute().top_0().left_0().w(px(r.w)).h(px(r.h)).rounded(radius))
        .child(div().absolute().top_0().left_0().size_full().child(content))
        // 描边 + 上沿受光亮边、下沿回光（theme.css --glass-shadow 的两道 inset）。
        .child(div().absolute().top_0().left_0().size_full().rounded(radius).border_1().border_color(rgba(0xffffffc7)).shadow(vec![
            BoxShadow { color: rgba(0xffffffe6).into(), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
            BoxShadow { color: rgba(0xffffff4d).into(), offset: point(px(0.), px(-1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
        ]))
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_backdrop(window);
        if !self.first_frame {
            self.first_frame = true;
            let started = self.started;
            log(format!("首次 render 开始 {:.1}ms", started.elapsed().as_secs_f32() * 1000.0));
            let target = self.scroll_to;
            let auto = self.autoscroll;
            let n = self.msgs.len();
            let switch_test = self.switch_test;
            window.on_next_frame(move |_, _| log(format!("首帧画完（下一帧开始）{:.1}ms epoch {}", started.elapsed().as_secs_f32() * 1000.0, epoch_ms())));
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(ix) = target { this.scroller.update(cx, |s, cx| { s.scroll_to_item(ix, cx); }); }
                    if auto { this.auto = Some(Auto { up: true, ix: n.saturating_sub(1), last: None, frames: Vec::new() }); log(format!("autoscroll 开始 epoch {}", epoch_ms())); }
                    cx.notify();
                });
                // 切换测试：按消息数从多到少挑几个会话来回切，每次隔 1.5 秒，耗时记进日志（和点左侧列表走同一个 select）。
                if switch_test {
                    let order = this.update(cx, |this, _| {
                        let mut by: Vec<usize> = (0..this.convs.len()).collect();
                        by.sort_by_key(|&i| std::cmp::Reverse(this.convs[i].count));
                        let big = by[0];
                        vec![by[1], big, by[2], big, by[by.len() / 2], big]
                    }).unwrap_or_default();
                    for ix in order {
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        let _ = this.update(cx, |this, cx| this.select(ix, cx));
                    }
                }
            }).detach();
        }
        if let Some((t, load)) = self.switching.take() {
            let n = self.msgs.len();
            window.on_next_frame(move |_, _| log(format!("切换 {n} 条：读库 {load:.1}ms，到下一帧 {:.1}ms", t.elapsed().as_secs_f32() * 1000.0)));
        }
        self.tick_autoscroll(window, cx);

        let (side, main) = rects(window.viewport_size());
        let [full, side_img, main_img] = self.backdrop.as_ref().unwrap().images.clone();
        let vp = window.viewport_size();
        div().size_full().relative().font_family("Microsoft YaHei UI").text_color(rgba(INK))
            .child(img(full).absolute().top_0().left_0().w(vp.width).h(vp.height))
            .child(glass(side, side_img, self.sidebar(cx)))
            .child(glass(main, main_img, self.chat()))
    }
}

fn main() {
    let started = Instant::now();
    log(format!("---- 启动 epoch {}", epoch_ms()));
    std::panic::set_hook(Box::new(|info| log(format!("panic: {info}\n{}", std::backtrace::Backtrace::force_capture()))));
    let args = args();
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        let theme = Theme::global_mut(cx);
        theme.font_family = "Microsoft YaHei UI".into();
        theme.font_size = px(13.);
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("同席 · GPUI 小样".into()), ..Default::default() }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| Sample::new(args, started, window, cx))).detach();
        cx.on_window_closed(|cx, _| { if cx.windows().is_empty() { cx.quit(); } }).detach();
    });
}
