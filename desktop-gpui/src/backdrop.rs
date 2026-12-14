//! 主题背景与「磨砂」近似：GPUI 没有元素级 backdrop-filter，所以背景在 CPU 上合成一次，
//! 每块玻璃面板取自己那块区域、按同席的参数模糊 + 提饱和 + 铺白，当成一张图垫在面板底下。
//! 数值照 src/theme.css 与 theme_picker.ts（立绘：会话区居中、四边渐隐、正片叠底；浓淡滑条三档插值）。

use image::{imageops, Rgba, RgbaImage};

/// 浓淡 0～100 对应的参数（theme_picker.ts 的 VEILS / veilAt）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Veil { pub cover: f32, pub figure: f32, pub blur: f32, pub panel: f32 }

pub fn veil_at(value: f32) -> Veil {
    let soft = [0.66, 0.42, 20.0, 0.56];
    let medium = [0.34, 0.16, 12.0, 0.44];
    let clear = [0.12, 0.0, 0.0, 0.12];
    let (a, b, t) = if value <= 50.0 { (soft, medium, value / 50.0) } else { (medium, clear, (value - 50.0) / 50.0) };
    let m = |i: usize| a[i] + (b[i] - a[i]) * t;
    Veil { cover: m(0), figure: m(1), blur: m(2), panel: m(3) }
}

/// 一块面板在窗口里的位置（逻辑像素）。
#[derive(Clone, Copy, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Figure, Cover }

/// 整窗背景（物理像素）。
pub fn compose(picture: Option<&RgbaImage>, mode: &Mode, veil: &Veil, w: u32, h: u32, scale: f32) -> RgbaImage {
    let (w, h) = (w.max(1), h.max(1));
    let scale = scale.max(0.1);
    let mut out = gradient(w, h, scale);
    let Some(pic) = picture else { return out };
    let (lw, lh) = (w as f32 / scale, h as f32 / scale);
    // 图层本身：四周补位（边缘延伸）+ 主图，整层正片叠底到柔光底色上（白底立绘才这样，彩底不叠底）。
    let mut layer = imageops::resize(&edge_fill(pic, mode), w, h, imageops::FilterType::Triangle);
    layer = blur(&layer, 16.0 * scale);
    let ar = pic.width() as f32 / pic.height() as f32;
    let (fx, fy, fw, fh) = match mode {
        // .bg-layer.figure::after：贴底、在会话区（侧栏 252 之外）正中，高 min(100%, (100vw-280)/ar)。
        Mode::Figure => {
            let fh = lh.min((lw - 280.0) / ar);
            let fw = fh * ar;
            (lw / 2.0 + 126.0 - fw / 2.0, lh - fh, fw, fh)
        }
        // 横图：按宽度完整显示、竖直居中。
        Mode::Cover => { let fh = lw / ar; (0.0, (lh - fh) / 2.0, lw, fh) }
    };
    let (px, py, pw, ph) = ((fx * scale) as i64, (fy * scale) as i64, (fw * scale) as u32, (fh * scale) as u32);
    let scaled = imageops::resize(pic, pw.max(1), ph.max(1), imageops::FilterType::CatmullRom);
    for y in 0..ph {
        for x in 0..pw {
            let (ox, oy) = (px + x as i64, py + y as i64);
            if ox < 0 || oy < 0 || ox >= w as i64 || oy >= h as i64 { continue; }
            let (u, v) = (x as f32 / pw as f32, 1.0 - y as f32 / ph as f32); // v 从下往上
            let mask = match mode {
                Mode::Figure => ramp(u, 0.14) * ramp(1.0 - u, 0.14) * ramp(v, 0.10) * ramp(1.0 - v, 0.08),
                Mode::Cover => ramp(v, 0.08) * ramp(1.0 - v, 0.08),
            };
            let s = scaled.get_pixel(x, y);
            let a = mask * s[3] as f32 / 255.0;
            let d = layer.get_pixel_mut(ox as u32, oy as u32);
            for c in 0..3 { d[c] = (d[c] as f32 * (1.0 - a) + s[c] as f32 * a) as u8; }
        }
    }
    let figure = matches!(mode, Mode::Figure);
    let veil_alpha = if figure { veil.figure } else { veil.cover };
    for (o, l) in out.pixels_mut().zip(layer.pixels()) {
        for c in 0..3 {
            let v = if figure { o[c] as f32 * l[c] as f32 / 255.0 } else { l[c] as f32 };
            let white = [246.0, 245.0, 252.0][c];
            o[c] = (v * (1.0 - veil_alpha) + white * veil_alpha) as u8;
        }
    }
    out
}

/// 面板底图：取整窗背景里面板那一块，blur + saturate(1.25)，再铺白（白底按横向三段渐变：左 a、55% 处 a*.77、右 a*.38；
/// 侧栏传同一个 a 三段即纯色）。
pub fn panel(full: &RgbaImage, r: Rect, scale: f32, blur_px: f32, white: [f32; 3]) -> RgbaImage {
    // 多取一圈再裁回来，边上的模糊才取得到面板外的颜色（和 backdrop-filter 一样）。
    let pad = (blur_px * scale * 2.0).ceil() as i64;
    let (x0, y0) = ((r.x * scale) as i64 - pad, (r.y * scale) as i64 - pad);
    let (cw, ch) = (((r.w * scale).round().max(1.0) as i64 + pad * 2).max(1), ((r.h * scale).round().max(1.0) as i64 + pad * 2).max(1));
    let mut crop = RgbaImage::new(cw as u32, ch as u32);
    for y in 0..ch {
        for x in 0..cw {
            let sx = (x0 + x).clamp(0, full.width() as i64 - 1) as u32;
            let sy = (y0 + y).clamp(0, full.height() as i64 - 1) as u32;
            crop.put_pixel(x as u32, y as u32, *full.get_pixel(sx, sy));
        }
    }
    let blurred = if blur_px > 0.5 { blur(&crop, blur_px * scale) } else { crop };
    let out_w = ((r.w * scale).round().max(1.0) as u32).min(blurred.width().saturating_sub(pad as u32).max(1));
    let out_h = ((r.h * scale).round().max(1.0) as u32).min(blurred.height().saturating_sub(pad as u32).max(1));
    let mut out = imageops::crop_imm(&blurred, pad as u32, pad as u32, out_w, out_h).to_image();
    let width = (out.width() as f32).max(1.0);
    for (x, _, p) in out.enumerate_pixels_mut() {
        let t = x as f32 / width;
        let a = if t < 0.55 { white[0] + (white[1] - white[0]) * t / 0.55 } else { white[1] + (white[2] - white[1]) * (t - 0.55) / 0.45 };
        saturate(p, 1.25);
        for c in 0..3 { p[c] = (p[c] as f32 * (1.0 - a) + 255.0 * a) as u8; }
    }
    out
}

/// 整窗底图：侧栏、主区贴满窗口成一层（v3.8.8 起的扁平化），各自按同席参数磨砂、铺白后贴回同一张图。
/// 侧栏：白底至少 .32、磨砂至少 8px；立绘主题主区白底横向渐淡（a、55% 处 a*.77、右 a*.38）、磨砂 .67 倍（theme.css @media min-width 601）。
pub fn flat(full: &RgbaImage, sidebar: f32, scale: f32, veil: &Veil, figure: bool) -> RgbaImage {
    let scale = scale.max(0.1);
    let (w, h) = ((full.width() as f32 / scale).max(2.0), (full.height() as f32 / scale).max(1.0));
    let sidebar_w = sidebar.clamp(1.0, (w - 1.0).max(1.0));
    let main_w = (w - sidebar_w).max(1.0);
    let mut out = full.clone();
    let side = panel(full, Rect { x: 0.0, y: 0.0, w: sidebar_w, h }, scale, veil.blur.max(8.0), [veil.panel.max(0.32); 3]);
    let a = veil.panel;
    let main = panel(full, Rect { x: sidebar_w, y: 0.0, w: main_w, h }, scale, veil.blur * if figure { 0.67 } else { 1.0 }, if figure { [a, a * 0.77, a * 0.38] } else { [a; 3] });
    imageops::replace(&mut out, &side, 0, 0);
    let main_x = ((sidebar_w * scale).round() as i64).clamp(0, (full.width().saturating_sub(1)) as i64);
    imageops::replace(&mut out, &main, main_x, 0);
    out
}

/// 后台线程专用：一次完成整窗合成、磨砂铺白与 RGBA→BGRA 转换，主线程只需零拷贝包装为 `RenderImage`。
pub fn compose_flat_bgra(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    width: f32,
    height: f32,
    sidebar_w: f32,
    scale: f32,
) -> RgbaImage {
    let scale = scale.max(0.1);
    let pw = (width * scale).round().max(1.0) as u32;
    let ph = (height * scale).round().max(1.0) as u32;
    let full = compose(picture, mode, veil, pw, ph, scale);
    let mut flat = flat(&full, sidebar_w, scale, veil, matches!(mode, Mode::Figure));
    for p in flat.pixels_mut() {
        p.0.swap(0, 2);
    }
    flat
}

/// 按钮色的色相（accent.ts 的 hueOf）：按饱和度给色相投票，洋红到桃那段只算一成，几乎全是白灰时用默认 248。
pub fn hue(picture: &RgbaImage) -> f32 {
    let small = imageops::resize(picture, 48, 48, imageops::FilterType::Triangle);
    let mut bins = [0f64; 36];
    let mut total = 0f64;
    for p in small.pixels() {
        let (r, g, b) = (p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let chroma = max - min;
        if chroma < 0.08 || p[3] < 128 { continue; }
        let h = if max == r { ((g - b) / chroma) % 6.0 } else if max == g { (b - r) / chroma + 2.0 } else { (r - g) / chroma + 4.0 };
        let h = (h * 60.0 + 360.0) % 360.0;
        let weight = chroma * if h >= 315.0 || h < 45.0 { 0.1 } else { 1.0 };
        bins[(h / 10.0) as usize % 36] += weight;
        total += weight;
    }
    if total < 48.0 * 48.0 * 0.01 { return 248.0; }
    let score = |i: usize| bins[i] + bins[(i + 35) % 36] * 0.5 + bins[(i + 1) % 36] * 0.5;
    let best = (0..36).fold(0, |best, i| if score(i) > score(best) { i } else { best });
    best as f32 * 10.0 + 5.0
}

/// 0..edge 线性渐入，之后为 1。
fn ramp(t: f32, edge: f32) -> f32 { (t / edge).clamp(0.0, 1.0) }

/// 大半径高斯：先缩小再糊再放大，比原尺寸糊快一个量级，肉眼看不出差别。
fn blur(img: &RgbaImage, sigma: f32) -> RgbaImage {
    if sigma < 0.5 { return img.clone(); }
    let f = (sigma / 3.0).max(1.0);
    let (w, h) = (img.width(), img.height());
    let small = imageops::resize(img, ((w as f32 / f) as u32).max(1), ((h as f32 / f) as u32).max(1), imageops::FilterType::Triangle);
    let small = imageops::blur(&small, sigma / f);
    imageops::resize(&small, w, h, imageops::FilterType::Triangle)
}

/// CSS saturate() 的矩阵。
fn saturate(p: &mut Rgba<u8>, s: f32) {
    let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
    let m = [
        [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
        [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
        [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
    ];
    for c in 0..3 { p[c] = (m[c][0] * r + m[c][1] * g + m[c][2] * b).clamp(0.0, 255.0) as u8; }
}

/// 同席的柔光底色：四团径向渐变叠在 135° 线性渐变上（theme.css .theme-backdrop）。
fn gradient(w: u32, h: u32, scale: f32) -> RgbaImage {
    let (lw, lh) = (w as f32 / scale, h as f32 / scale);
    // (半径 x, 半径 y, 中心 x%, 中心 y%, rgb, alpha, 透明处的 t)，CSS 里写在前面的在上层，所以倒着画。
    let radials: [(f32, f32, f32, f32, [f32; 3], f32, f32); 4] = [
        (900.0, 640.0, 0.06, -0.04, [216.0, 206.0, 246.0], 0.85, 0.62),
        (820.0, 720.0, 1.04, 1.04, [192.0, 220.0, 247.0], 0.90, 0.62),
        (640.0, 520.0, 0.58, 0.38, [233.0, 245.0, 241.0], 0.75, 0.70),
        (520.0, 420.0, 0.82, 0.08, [246.0, 222.0, 238.0], 0.60, 0.70),
    ];
    let stops = [(0.0, [245.0, 243.0, 251.0]), (0.55, [238.0, 243.0, 250.0]), (1.0, [246.0, 241.0, 246.0])];
    let diag = (lw + lh) / 2f32.sqrt(); // 135° 渐变线长度：|w sin| + |h cos|
    RgbaImage::from_fn(w, h, |x, y| {
        let (lx, ly) = (x as f32 / scale, y as f32 / scale);
        let t = (((lx - lw / 2.0) + (ly - lh / 2.0)) / 2f32.sqrt() / diag + 0.5).clamp(0.0, 1.0);
        let (i, j) = if t < 0.55 { (0, 1) } else { (1, 2) };
        let k = (t - stops[i].0) / (stops[j].0 - stops[i].0);
        let mut c: [f32; 3] = std::array::from_fn(|n| stops[i].1[n] + (stops[j].1[n] - stops[i].1[n]) * k);
        for (rx, ry, cx, cy, rgb, alpha, end) in radials.iter().rev() {
            let d = (((lx - cx * lw) / rx).powi(2) + ((ly - cy * lh) / ry).powi(2)).sqrt();
            let a = alpha * (1.0 - d / end).max(0.0);
            for n in 0..3 { c[n] = c[n] * (1.0 - a) + rgb[n] * a; }
        }
        Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
    })
}

/// 四周补位：3×3 取色渐变上叠沿边 16 段边缘色（theme_picker.ts 的 edgeFill），边缘起伏大时只用取色渐变。
fn edge_fill(pic: &RgbaImage, mode: &Mode) -> RgbaImage {
    let (w, h) = (pic.width(), pic.height());
    let cover = matches!(mode, Mode::Cover);
    let (ow, oh) = if cover { (16, 8) } else { (8, 16) };
    let mut out = imageops::resize(&imageops::resize(pic, 3, 3, imageops::FilterType::Triangle), ow, oh, imageops::FilterType::Triangle);
    let band = |x: u32, y: u32, bw: u32, bh: u32| {
        let s = imageops::crop_imm(pic, x, y, bw.max(1), bh.max(1)).to_image();
        if cover { imageops::resize(&s, 16, 1, imageops::FilterType::Triangle) } else { imageops::resize(&s, 1, 16, imageops::FilterType::Triangle) }
    };
    let b3 = |n: u32| (n as f32 * 0.03) as u32;
    let (a, b) = if cover {
        (band(0, 0, w, b3(h)), band(0, h - b3(h).max(1), w, b3(h)))
    } else {
        (band(0, 0, b3(w), h), band(w - b3(w).max(1), 0, b3(w), h))
    };
    let rough = |s: &RgbaImage| {
        let l: Vec<f32> = s.pixels().map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0).collect();
        l.windows(2).map(|p| (p[0] - p[1]).abs()).sum::<f32>() / (l.len() - 1) as f32
    };
    if rough(&a).max(rough(&b)) > 0.08 { return out; }
    let weights = if cover { [0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5] } else { [0.0, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5] };
    for (i, alpha) in weights.iter().enumerate() {
        let src = if i < 4 { &a } else { &b };
        for n in 0..16u32 {
            let (x, y) = if cover { (n, i as u32) } else { (i as u32, n) };
            let s = if cover { src.get_pixel(n, 0) } else { src.get_pixel(0, n) };
            let d = out.get_pixel_mut(x, y);
            for c in 0..3 { d[c] = (d[c] as f32 * (1.0 - alpha) + s[c] as f32 * alpha) as u8; }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn veil_matches_tongxi_stops() {
        let v = veil_at(50.0);
        assert!((v.panel - 0.44).abs() < 1e-6 && (v.blur - 12.0).abs() < 1e-6);
        let v = veil_at(100.0);
        assert!(v.figure.abs() < 1e-6 && (v.panel - 0.12).abs() < 1e-6);
    }
    #[test]
    fn panel_crop_has_panel_size() {
        let full = RgbaImage::from_pixel(200, 100, Rgba([100, 100, 100, 255])); // 灰色：saturate 不改它
        let p = panel(&full, Rect { x: 10.0, y: 10.0, w: 50.0, h: 40.0 }, 2.0, 8.0, [0.3, 0.3, 0.3]);
        assert_eq!((p.width(), p.height()), (100, 80));
        // 纯色背景糊完还是那个色，再铺 30% 白。
        let px = p.get_pixel(50, 40);
        assert!((px[0] as i32 - (100.0 * 0.7 + 255.0 * 0.3) as i32).abs() <= 3, "{px:?}");
    }

    #[test]
    fn compose_flat_bgra_handles_tiny_dimensions_and_swaps_rb() {
        let pic = RgbaImage::from_pixel(16, 16, Rgba([220, 40, 20, 255]));
        let veil = veil_at(50.0);
        let tiny = compose_flat_bgra(Some(&pic), &Mode::Cover, &veil, 1.0, 1.0, 252.0, 1.0);
        assert_eq!((tiny.width(), tiny.height()), (1, 1));

        let out = compose_flat_bgra(Some(&pic), &Mode::Cover, &veil, 400.0, 200.0, 252.0, 1.0);
        assert_eq!((out.width(), out.height()), (400, 200));
        // BGRA：原本偏红（R>B）在 BGRA 里应为 B_byte > R_byte（index 2 > index 0）。
        let p = out.get_pixel(320, 100);
        assert!(p[2] > p[0], "expected BGRA channel order, got {p:?}");
    }
}
