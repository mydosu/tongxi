//! 主题背景与「磨砂」近似：GPUI 没有元素级 backdrop-filter，所以背景在 CPU 上合成一次，
//! 每块玻璃面板取自己那块区域、按同席的参数模糊 + 提饱和 + 铺白 + 叠细噪点，当成一张图垫在面板底下。
//! 数值照 src/theme.css 与 theme_picker.ts（立绘：会话区居中、四边渐隐、白底正片叠底/彩底正常叠放；浓淡滑条三档插值）。

use std::sync::{Arc, Mutex};

use image::{imageops, Rgba, RgbaImage};

/// 浓淡 0～100 对应的参数（theme_picker.ts 的 VEILS / veilAt）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Veil {
    pub cover: f32,
    pub figure: f32,
    pub blur: f32,
    pub panel: f32,
}

pub fn veil_at(value: f32) -> Veil {
    let soft = [0.66, 0.42, 20.0, 0.56];
    let medium = [0.34, 0.16, 12.0, 0.44];
    let clear = [0.12, 0.0, 0.0, 0.12];
    let (a, b, t) = if value <= 50.0 {
        (soft, medium, value / 50.0)
    } else {
        (medium, clear, (value - 50.0) / 50.0)
    };
    let m = |i: usize| a[i] + (b[i] - a[i]) * t;
    Veil {
        cover: m(0),
        figure: m(1),
        blur: m(2),
        panel: m(3),
    }
}

/// 主题背景附加外观参数（G-024 / G-055）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropStyle {
    /// 横图铺满竖直焦点（0..=100，默认 30 偏上）。
    pub focus: f32,
    /// 是否内置柔光图（纱减半，直接 cover 居中不走四周补位/上下渐隐，不触发暗图加厚面板）。
    pub pastel: bool,
    /// 是否非白底立绘（正常叠放 + 顶部 18% 渐隐，避免正片叠底压成暗方框）。
    pub tinted: bool,
    /// 48×48 平均亮度（0..=1），暗图自动加厚玻璃面板白底与模糊（G-055）。
    pub light: f32,
}

impl Default for BackdropStyle {
    fn default() -> Self {
        Self {
            focus: 30.0,
            pastel: false,
            tinted: false,
            light: 1.0,
        }
    }
}

/// 图片 48×48 采样外观特征（theme_picker.ts 的 Look）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub hue: f32,
    pub light: f32,
    pub white_edges: bool,
}

static ACTIVE_STYLE: Mutex<BackdropStyle> = Mutex::new(BackdropStyle {
    focus: 30.0,
    pastel: false,
    tinted: false,
    light: 1.0,
});

/// 供 `theme_picker.rs` 在不改动 `main.rs` 7 参调用签名的前提下同步当前主题外观参数。
pub fn set_active_style(style: BackdropStyle) {
    *ACTIVE_STYLE.lock().unwrap_or_else(|e| e.into_inner()) = BackdropStyle {
        focus: style.focus.clamp(0.0, 100.0),
        pastel: style.pastel,
        tinted: style.tinted,
        light: style.light.clamp(0.0, 1.0),
    };
}

pub fn active_style() -> BackdropStyle {
    *ACTIVE_STYLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 一块面板在窗口里的位置（逻辑像素）。
#[derive(Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Figure,
    Cover,
}

/// 暗图视觉保护（theme_picker.ts:110-112，G-055）：
/// 非柔光图时，图越暗，面板白底越厚、磨砂越重，滑条拉到清晰也保住深色文字可读性。
pub fn adjusted_veil_for_style(veil: &Veil, style: &BackdropStyle) -> Veil {
    let dark = if style.pastel {
        0.0
    } else {
        ((0.62 - style.light) / 0.37).clamp(0.0, 1.0)
    };
    Veil {
        cover: if style.pastel { veil.cover * 0.5 } else { veil.cover },
        figure: if style.pastel { veil.figure * 0.5 } else { veil.figure },
        blur: veil.blur.max(12.0 * dark),
        panel: veil.panel.max(0.12 + 0.48 * dark),
    }
}

/// 采样图片色相、平均亮度与左上右三边白边比例（theme_picker.ts:147-160）。
pub fn inspect(picture: &RgbaImage) -> Look {
    let small = imageops::resize(picture, 48, 48, imageops::FilterType::Triangle);
    let mut light_sum = 0.0f64;
    let mut edge_sum = 0.0f64;
    let mut edges = 0usize;
    for y in 0..48 {
        for x in 0..48 {
            let p = small.get_pixel(x, y);
            let alpha = p[3] as f64 / 255.0;
            let lum = (0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64) / 255.0;
            light_sum += lum * alpha + (1.0 - alpha);
            if x == 0 || x == 47 || y == 0 {
                let min_rgb = p[0].min(p[1]).min(p[2]) as f64 / 255.0;
                edge_sum += min_rgb * alpha + (1.0 - alpha);
                edges += 1;
            }
        }
    }
    Look {
        hue: hue(picture),
        light: (light_sum / (48.0 * 48.0)) as f32,
        white_edges: edges > 0 && (edge_sum / edges as f64) > 0.88,
    }
}

/// 整窗背景（物理像素，沿用当前生效的 `BackdropStyle`）。
#[allow(dead_code)]
pub fn compose(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    w: u32,
    h: u32,
    scale: f32,
) -> RgbaImage {
    let style = active_style();
    compose_with(picture, mode, veil, &style, w, h, scale)
}

/// 整窗背景（物理像素，显式传入 `focus` / `pastel` / `tinted` / `light`）。
pub fn compose_with(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    style: &BackdropStyle,
    w: u32,
    h: u32,
    scale: f32,
) -> RgbaImage {
    let (w, h) = (w.max(1), h.max(1));
    let scale = scale.max(0.1);
    let mut out = gradient(w, h, scale);
    let Some(pic) = picture else { return out };
    let (lw, lh) = (w as f32 / scale, h as f32 / scale);
    let eff = adjusted_veil_for_style(veil, style);
    let figure = matches!(mode, Mode::Figure);

    // 内置柔光图（pastel）与彩底立绘（tinted）不走整张 edge_fill 补位暗底；
    // 白底立绘和自定义横图先铺四周取色扩展层并模糊作为底衬。
    let mut layer = if style.pastel && !figure {
        RgbaImage::new(w, h)
    } else if figure && style.tinted {
        out.clone()
    } else {
        let base = imageops::resize(&edge_fill(pic, mode), w, h, imageops::FilterType::Triangle);
        blur(&base, 16.0 * scale)
    };

    let ar = (pic.width() as f32 / pic.height().max(1) as f32).max(0.01);
    let focus_t = (style.focus.clamp(0.0, 100.0)) / 100.0;
    let (fx, fy, fw, fh) = match mode {
        // .bg-layer.figure::after：贴底、在会话区（侧栏 252 之外）正中，高 min(100%, (100vw-280)/ar)。
        Mode::Figure => {
            let fh = lh.min((lw - 280.0).max(120.0) / ar);
            let fw = fh * ar;
            (lw / 2.0 + 126.0 - fw / 2.0, lh - fh, fw, fh)
        }
        // 内置 pastel 横图按 CSS cover 居中铺满；自定义横图按 focus_t 竖直定位（偏上 30%）。
        Mode::Cover if style.pastel => {
            let cov = (lw / pic.width().max(1) as f32).max(lh / pic.height().max(1) as f32);
            let fw = pic.width() as f32 * cov;
            let fh = pic.height() as f32 * cov;
            ((lw - fw) * 0.5, (lh - fh) * 0.5, fw, fh)
        }
        Mode::Cover => {
            let fh = lw / ar;
            (0.0, (lh - fh) * focus_t, lw, fh)
        }
    };

    let (px, py, pw, ph) = (
        (fx * scale).round() as i64,
        (fy * scale).round() as i64,
        (fw * scale).round().max(1.0) as u32,
        (fh * scale).round().max(1.0) as u32,
    );
    let scaled = imageops::resize(pic, pw, ph, imageops::FilterType::CatmullRom);
    for y in 0..ph {
        for x in 0..pw {
            let (ox, oy) = (px + x as i64, py + y as i64);
            if ox < 0 || oy < 0 || ox >= w as i64 || oy >= h as i64 {
                continue;
            }
            let (u, v) = (x as f32 / pw as f32, 1.0 - y as f32 / ph as f32); // v=0 底，v=1 顶
            let mask = match mode {
                Mode::Figure if style.tinted => {
                    // 彩底立绘（theme.css:51）：左右 14%、底边 16%、顶边 18% 渐隐。
                    ramp(u, 0.14) * ramp(1.0 - u, 0.14) * ramp(v, 0.16) * ramp(1.0 - v, 0.18)
                }
                Mode::Figure => {
                    ramp(u, 0.14) * ramp(1.0 - u, 0.14) * ramp(v, 0.10) * ramp(1.0 - v, 0.08)
                }
                Mode::Cover if style.pastel => 1.0,
                // 横图上下渐隐 12%（theme.css + G-060）。
                Mode::Cover => ramp(v, 0.12) * ramp(1.0 - v, 0.12),
            };
            let s = scaled.get_pixel(x, y);
            let a = mask * s[3] as f32 / 255.0;
            let d = layer.get_pixel_mut(ox as u32, oy as u32);
            for c in 0..3 {
                d[c] = (d[c] as f32 * (1.0 - a) + s[c] as f32 * a) as u8;
            }
            d[3] = 255;
        }
    }

    let multiply = figure && !style.tinted;
    let veil_alpha = if figure { eff.figure } else { eff.cover };
    for (o, l) in out.pixels_mut().zip(layer.pixels()) {
        for c in 0..3 {
            let v = if multiply {
                o[c] as f32 * l[c] as f32 / 255.0
            } else {
                l[c] as f32
            };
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
    let (cw, ch) = (
        ((r.w * scale).round().max(1.0) as i64 + pad * 2).max(1),
        ((r.h * scale).round().max(1.0) as i64 + pad * 2).max(1),
    );
    let mut crop = RgbaImage::new(cw as u32, ch as u32);
    for y in 0..ch {
        for x in 0..cw {
            let sx = (x0 + x).clamp(0, full.width() as i64 - 1) as u32;
            let sy = (y0 + y).clamp(0, full.height() as i64 - 1) as u32;
            crop.put_pixel(x as u32, y as u32, *full.get_pixel(sx, sy));
        }
    }
    let blurred = if blur_px > 0.5 {
        blur(&crop, blur_px * scale)
    } else {
        crop
    };
    let out_w = ((r.w * scale).round().max(1.0) as u32)
        .min(blurred.width().saturating_sub(pad as u32).max(1));
    let out_h = ((r.h * scale).round().max(1.0) as u32)
        .min(blurred.height().saturating_sub(pad as u32).max(1));
    let mut out = imageops::crop_imm(&blurred, pad as u32, pad as u32, out_w, out_h).to_image();
    let width = (out.width() as f32).max(1.0);
    for (x, _, p) in out.enumerate_pixels_mut() {
        let t = x as f32 / width;
        let a = if t < 0.55 {
            white[0] + (white[1] - white[0]) * t / 0.55
        } else {
            white[1] + (white[2] - white[1]) * (t - 0.55) / 0.45
        };
        saturate(p, 1.25);
        for c in 0..3 {
            p[c] = (p[c] as f32 * (1.0 - a) + 255.0 * a) as u8;
        }
    }
    out
}

/// Q-09：`theme.css:710-711` SVG `feTurbulence` 精确移植（`type=fractalNoise`、`baseFrequency=0.9`、`numOctaves=2`、`stitchTiles=stitch`）。
/// 参考 W3C Filter Effects Level 1 参考算法与 `resvg` `crates/resvg/src/filter/turbulence.rs`（同源四路独立 Perlin 梯度噪声 + `linearRGB→sRGB`），
/// 瓦片边长 `round(160 * scale)` 并按 `scale` 缓存，仅在缓存背景合成时叠加，不增加常规重绘。
pub(crate) struct NoiseTile {
    pub(crate) size: usize,
    pub(crate) pixels: Vec<[f32; 4]>,
}

pub(crate) fn fractal_noise_tile_for(scale: f32) -> Arc<NoiseTile> {
    let size = (160.0 * scale.max(0.1)).round().max(1.0) as usize;
    static CACHE: Mutex<Vec<(usize, Arc<NoiseTile>)>> = Mutex::new(Vec::new());
    if let Some(hit) = CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(s, _)| *s == size)
        .map(|(_, t)| t.clone())
    {
        return hit;
    }

    let tile = Arc::new(generate_feturbulence_tile(size, 0.9, 2, 0));
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.iter().find(|(s, _)| *s == size).map(|(_, t)| t.clone()) {
        return hit;
    }
    if cache.len() >= 4 {
        cache.remove(0);
    }
    cache.push((size, tile.clone()));
    tile
}

#[allow(dead_code)]
pub(crate) fn fractal_noise_tile() -> Arc<NoiseTile> {
    fractal_noise_tile_for(1.0)
}

fn generate_feturbulence_tile(size: usize, base_freq: f64, num_octaves: u32, mut seed: i32) -> NoiseTile {
    const RAND_M: i32 = 2_147_483_647;
    const RAND_A: i32 = 16_807;
    const RAND_Q: i32 = 127_773;
    const RAND_R: i32 = 2_836;
    const B_SIZE: usize = 0x100;
    const B_SIZE_32: i32 = 0x100;
    const B_LEN: usize = B_SIZE + B_SIZE + 2;
    const BM: i32 = 0xff;
    const PERLIN_N: i32 = 0x1000;

    #[inline]
    fn random(seed: i32) -> i32 {
        let mut res = RAND_A * (seed % RAND_Q) - RAND_R * (seed / RAND_Q);
        if res <= 0 {
            res += RAND_M;
        }
        res
    }

    #[inline]
    fn s_curve(t: f64) -> f64 {
        t * t * (3.0 - 2.0 * t)
    }

    #[inline]
    fn linear_to_srgb(v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    }

    if seed <= 0 {
        seed = -seed % (RAND_M - 1) + 1;
    }
    if seed > RAND_M - 1 {
        seed = RAND_M - 1;
    }

    let mut lattice = [0usize; B_LEN];
    let mut gradient = [[[0.0f64; 2]; B_LEN]; 4];
    for ch in 0..4 {
        for i in 0..B_SIZE {
            lattice[i] = i;
            for j in 0..2 {
                seed = random(seed);
                gradient[ch][i][j] =
                    ((seed % (B_SIZE_32 + B_SIZE_32)) - B_SIZE_32) as f64 / B_SIZE_32 as f64;
            }
            let s = (gradient[ch][i][0].powi(2) + gradient[ch][i][1].powi(2)).sqrt();
            gradient[ch][i][0] /= s;
            gradient[ch][i][1] /= s;
        }
    }
    for i in (1..B_SIZE).rev() {
        seed = random(seed);
        let j = (seed % B_SIZE_32) as usize;
        lattice.swap(i, j);
    }
    for i in 0..(B_SIZE + 2) {
        lattice[B_SIZE + i] = lattice[i];
        for ch in 0..4 {
            gradient[ch][B_SIZE + i] = gradient[ch][i];
        }
    }

    // stitchTiles=stitch：在 160×160 CSS 像素周期上对齐频率，保证任意 DPI 缩放下瓦片边界无缝。
    let tile_span = 160.0f64;
    let lo_freq = (tile_span * base_freq).floor() / tile_span;
    let hi_freq = (tile_span * base_freq).ceil() / tile_span;
    let adj_freq = if base_freq / lo_freq < hi_freq / base_freq {
        lo_freq
    } else {
        hi_freq
    };
    let w_init = (tile_span * adj_freq + 0.5) as i32;
    let sx = size as f64 / tile_span;

    let noise2 = |ch: usize, x: f64, y: f64, span: i32, wx: i32, wy: i32| -> f64 {
        let tx = x + PERLIN_N as f64;
        let mut bx0 = tx as i32;
        let mut bx1 = bx0 + 1;
        let rx0 = tx - tx as i64 as f64;
        let rx1 = rx0 - 1.0;

        let ty = y + PERLIN_N as f64;
        let mut by0 = ty as i32;
        let mut by1 = by0 + 1;
        let ry0 = ty - ty as i64 as f64;
        let ry1 = ry0 - 1.0;

        if bx0 >= wx { bx0 -= span; }
        if bx1 >= wx { bx1 -= span; }
        if by0 >= wy { by0 -= span; }
        if by1 >= wy { by1 -= span; }

        let bx0 = (bx0 & BM) as usize;
        let bx1 = (bx1 & BM) as usize;
        let by0 = (by0 & BM) as usize;
        let by1 = (by1 & BM) as usize;

        let i = lattice[bx0];
        let j = lattice[bx1];
        let b00 = lattice[i + by0];
        let b10 = lattice[j + by0];
        let b01 = lattice[i + by1];
        let b11 = lattice[j + by1];

        let u_x = s_curve(rx0);
        let u_y = s_curve(ry0);
        let g = &gradient[ch];
        let a0 = rx0 * g[b00][0] + ry0 * g[b00][1];
        let a1 = rx1 * g[b10][0] + ry0 * g[b10][1];
        let a = a0 + u_x * (a1 - a0);
        let b0 = rx0 * g[b01][0] + ry1 * g[b01][1];
        let b1 = rx1 * g[b11][0] + ry1 * g[b11][1];
        let b = b0 + u_x * (b1 - b0);
        a + u_y * (b - a)
    };

    let mut pixels = vec![[0.5f32; 4]; size * size];
    for py in 0..size {
        let ty = py as f64 / sx;
        for px in 0..size {
            let tx = px as f64 / sx;
            let mut rgba = [0.0f32; 4];
            for ch in 0..4 {
                let mut span = w_init;
                let mut wx = (tx * adj_freq + PERLIN_N as f64 + span as f64) as i32;
                let mut wy = (ty * adj_freq + PERLIN_N as f64 + span as f64) as i32;
                let mut x = tx * adj_freq;
                let mut y = ty * adj_freq;
                let mut sum = 0.0f64;
                let mut ratio = 1.0f64;
                for _ in 0..num_octaves {
                    sum += noise2(ch, x, y, span, wx, wy) / ratio;
                    x *= 2.0;
                    y *= 2.0;
                    ratio *= 2.0;
                    span *= 2;
                    wx = 2 * wx - PERLIN_N;
                    wy = 2 * wy - PERLIN_N;
                }
                let lin = ((sum + 1.0) * 0.5).clamp(0.0, 1.0) as f32;
                rgba[ch] = if ch < 3 { linear_to_srgb(lin) } else { lin };
            }
            pixels[py * size + px] = rgba;
        }
    }
    NoiseTile { size, pixels }
}

/// Interleaved Gradient Noise (Jimenez 2014) 差分生成 [-1, 1] 对称三角分布（TPDF）高频抖动，用于消除 8-bit 量化色带。
#[inline]
fn ign_tpdf(x: f32, y: f32, ch: usize) -> f32 {
    #[inline]
    fn ign(px: f32, py: f32) -> f32 {
        (52.982_918 * (0.067_110_56 * px + 0.005_837_15 * py).fract()).fract()
    }
    let ox = [0.0f32, 37.0, 73.0][ch];
    let oy = [0.0f32, 53.0, 19.0][ch];
    ign(x + ox, y + oy) - ign(x + ox + 17.0, y + oy + 31.0)
}

#[inline]
fn soft_light_channel(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
    } else {
        let d = if cb <= 0.25 {
            ((16.0 * cb - 12.0) * cb + 4.0) * cb
        } else {
            cb.sqrt()
        };
        cb + (2.0 * cs - 1.0) * (d - cb)
    }
}

/// 模拟 CSS `backdrop-filter` 隔离组内的 `mix-blend-mode: soft-light`（`theme.css:710-711`）：
/// 浏览器中 `.sidebar/.main` 自身背景为半透明纯白 `rgba(255,255,255, a_b)`，`::after` 先与该半透明白底按 W3C §10.2
/// 混合（其中 `soft_light(1.0, C_s) == 1.0`），再 `SourceOver` 叠到模糊背景 `C_bg` 上：
/// `C_final = a_b + (1 - a_s) * (C_panel - a_b) + a_s * (1 - a_b) * C_s`（其中 `C_panel = (1 - a_b) * C_bg + a_b`）。
fn apply_frosted_noise(img: &mut RgbaImage, scale: f32, main_x: u32, side_a: f32, main_white: [f32; 3]) {
    let tile = fractal_noise_tile_for(scale);
    let n = tile.size;
    let opacity = 0.40f32;
    let main_w = img.width().saturating_sub(main_x).max(1) as f32;
    for (x, y, p) in img.enumerate_pixels_mut() {
        let a_b = if x < main_x {
            side_a
        } else {
            let t = (x - main_x) as f32 / main_w;
            if t < 0.55 {
                main_white[0] + (main_white[1] - main_white[0]) * t / 0.55
            } else {
                main_white[1] + (main_white[2] - main_white[1]) * (t - 0.55) / 0.45
            }
        };
        let rgba = tile.pixels[(y as usize % n) * n + (x as usize % n)];
        let a_s = rgba[3] * opacity;
        for c in 0..3 {
            let c_panel = p[c] as f32 / 255.0;
            let _ = soft_light_channel(1.0, rgba[c]); // W3C soft-light 对纯白底恒为 1.0
            let blended = a_b + (1.0 - a_s) * (c_panel - a_b) + a_s * (1.0 - a_b) * rgba[c];
            let dither = ign_tpdf(x as f32, y as f32, c) * (0.5 / 255.0);
            p[c] = ((blended + dither).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

/// 素净背景卡片双径向柔和渐变缩略图（theme.css `.theme-thumb.plain`，R2-4）。
pub fn plain_thumb_image(w: u32, h: u32) -> RgbaImage {
    let w = w.max(1);
    let h = h.max(1);
    let (wf, hf) = (w as f32, h as f32);
    // radial-gradient(circle at 20% 10%, #dcd2f6, transparent 60%)
    let (x1, y1) = (0.2 * wf, 0.1 * hf);
    let r1 = (wf - x1).hypot(hf - y1) * 0.60;
    // radial-gradient(circle at 90% 90%, #cfe2f6, transparent 60%)
    let (x2, y2) = (0.9 * wf, 0.9 * hf);
    let r2 = x2.hypot(y2) * 0.60;
    let blend = |dst: [f32; 3], src: [f32; 3], a: f32| -> [f32; 3] {
        [
            dst[0] * (1.0 - a) + src[0] * a,
            dst[1] * (1.0 - a) + src[1] * a,
            dst[2] * (1.0 - a) + src[2] * a,
        ]
    };
    RgbaImage::from_fn(w, h, |x, y| {
        let px = x as f32 + 0.5;
        let py = y as f32 + 0.5;
        let mut rgb = [244.0f32, 242.0, 251.0]; // #f4f2fb
        let a2 = (1.0 - (px - x2).hypot(py - y2) / r2.max(1.0)).clamp(0.0, 1.0);
        rgb = blend(rgb, [207.0, 226.0, 246.0], a2); // #cfe2f6
        let a1 = (1.0 - (px - x1).hypot(py - y1) / r1.max(1.0)).clamp(0.0, 1.0);
        rgb = blend(rgb, [220.0, 210.0, 246.0], a1); // #dcd2f6
        image::Rgba([
            rgb[0].round().clamp(0.0, 255.0) as u8,
            rgb[1].round().clamp(0.0, 255.0) as u8,
            rgb[2].round().clamp(0.0, 255.0) as u8,
            255,
        ])
    })
}

/// 整窗底图：侧栏、主区贴满窗口成一层（v3.8.8 起的扁平化），各自按同席参数磨砂、铺白、叠细噪点后贴回同一张图。
pub fn flat(full: &RgbaImage, sidebar: f32, scale: f32, veil: &Veil, figure: bool) -> RgbaImage {
    let scale = scale.max(0.1);
    let (w, h) = (
        (full.width() as f32 / scale).max(2.0),
        (full.height() as f32 / scale).max(1.0),
    );
    let sidebar_w = sidebar.clamp(1.0, (w - 1.0).max(1.0));
    let main_w = (w - sidebar_w).max(1.0);
    let mut out = full.clone();
    let side_a = veil.panel.max(0.32);
    let side = panel(
        full,
        Rect { x: 0.0, y: 0.0, w: sidebar_w, h },
        scale,
        veil.blur.max(8.0),
        [side_a; 3],
    );
    let a = veil.panel;
    let main_white = if figure { [a, a * 0.77, a * 0.38] } else { [a; 3] };
    let main = panel(
        full,
        Rect { x: sidebar_w, y: 0.0, w: main_w, h },
        scale,
        veil.blur * if figure { 0.67 } else { 1.0 },
        main_white,
    );
    imageops::replace(&mut out, &side, 0, 0);
    let main_x = ((sidebar_w * scale).round() as i64).clamp(0, (full.width().saturating_sub(1)) as i64);
    imageops::replace(&mut out, &main, main_x, 0);
    apply_frosted_noise(&mut out, scale, main_x as u32, side_a, main_white);
    out
}

/// 后台线程专用：一次完成整窗合成、磨砂铺白、细噪点与 RGBA→BGRA 转换，主线程只需零拷贝包装为 `RenderImage`。
pub fn compose_flat_bgra(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    width: f32,
    height: f32,
    sidebar_w: f32,
    scale: f32,
) -> RgbaImage {
    let style = active_style();
    compose_flat_bgra_with(picture, mode, veil, &style, width, height, sidebar_w, scale)
}

/// 弹窗遮罩专用：在面板磨砂之上叠加重度模糊（对应 theme.css `.modal::backdrop` 的 `blur(5px)` 叠加效果），
/// 彻底消除底层锐利边缘并保留 100% 不透明背景供 `modal_shell` 铺满窗口（R4-A-3）。
pub fn modal_veil(veil: &Veil) -> Veil {
    Veil {
        cover: veil.cover.max(0.24),
        figure: veil.figure.max(0.14),
        blur: (veil.blur + 18.0).max(28.0),
        panel: veil.panel.max(0.32),
    }
}

pub fn compose_modal_flat_bgra(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    width: f32,
    height: f32,
    sidebar_w: f32,
    scale: f32,
) -> RgbaImage {
    let style = active_style();
    compose_modal_flat_bgra_with(picture, mode, veil, &style, width, height, sidebar_w, scale)
}

pub fn compose_modal_flat_bgra_with(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    style: &BackdropStyle,
    width: f32,
    height: f32,
    sidebar_w: f32,
    scale: f32,
) -> RgbaImage {
    let eff_scale = scale.max(0.1);
    let mv = modal_veil(veil);
    let mut flat_img = compose_flat_bgra_with(picture, mode, &mv, style, width, height, sidebar_w, eff_scale);
    // 再按 `.modal::backdrop` 叠加 5px 级全窗模糊，把侧栏/主区接缝也一起化开
    flat_img = blur(&flat_img, (5.0 * eff_scale).max(5.0));
    flat_img
}

pub fn compose_flat_bgra_with(
    picture: Option<&RgbaImage>,
    mode: &Mode,
    veil: &Veil,
    style: &BackdropStyle,
    width: f32,
    height: f32,
    sidebar_w: f32,
    scale: f32,
) -> RgbaImage {
    let scale = scale.max(0.1);
    let pw = (width * scale).round().max(1.0) as u32;
    let ph = (height * scale).round().max(1.0) as u32;
    let full = compose_with(picture, mode, veil, style, pw, ph, scale);
    let eff_veil = adjusted_veil_for_style(veil, style);
    let mut flat_img = flat(&full, sidebar_w, scale, &eff_veil, matches!(mode, Mode::Figure));
    for p in flat_img.pixels_mut() {
        p.0.swap(0, 2);
    }
    flat_img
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
        if chroma < 0.08 || p[3] < 128 {
            continue;
        }
        let h = if max == r {
            ((g - b) / chroma) % 6.0
        } else if max == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
        let h = (h * 60.0 + 360.0) % 360.0;
        let weight = chroma * if h >= 315.0 || h < 45.0 { 0.1 } else { 1.0 };
        bins[(h / 10.0) as usize % 36] += weight;
        total += weight;
    }
    if total < 48.0 * 48.0 * 0.01 {
        return 248.0;
    }
    let score = |i: usize| bins[i] + bins[(i + 35) % 36] * 0.5 + bins[(i + 1) % 36] * 0.5;
    let best = (0..36).fold(0, |best, i| if score(i) > score(best) { i } else { best });
    best as f32 * 10.0 + 5.0
}

/// 0..edge 线性渐入，之后为 1。
fn ramp(t: f32, edge: f32) -> f32 {
    (t / edge).clamp(0.0, 1.0)
}

/// 大半径高斯：先缩小再糊再放大，比原尺寸糊快一个量级，肉眼看不出差别。
fn blur(img: &RgbaImage, sigma: f32) -> RgbaImage {
    if sigma < 0.5 {
        return img.clone();
    }
    let f = (sigma / 3.0).max(1.0);
    let (w, h) = (img.width(), img.height());
    let small = imageops::resize(
        img,
        ((w as f32 / f) as u32).max(1),
        ((h as f32 / f) as u32).max(1),
        imageops::FilterType::Triangle,
    );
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
    for c in 0..3 {
        p[c] = (m[c][0] * r + m[c][1] * g + m[c][2] * b).clamp(0.0, 255.0) as u8;
    }
}

/// 同席的柔光底色：四团径向渐变叠在 135° 线性渐变上（theme.css .theme-backdrop）。
fn gradient(w: u32, h: u32, scale: f32) -> RgbaImage {
    let (lw, lh) = (w as f32 / scale, h as f32 / scale);
    let radials: [(f32, f32, f32, f32, [f32; 3], f32, f32); 4] = [
        (900.0, 640.0, 0.06, -0.04, [216.0, 206.0, 246.0], 0.85, 0.62),
        (820.0, 720.0, 1.04, 1.04, [192.0, 220.0, 247.0], 0.90, 0.62),
        (640.0, 520.0, 0.58, 0.38, [233.0, 245.0, 241.0], 0.75, 0.70),
        (520.0, 420.0, 0.82, 0.08, [246.0, 222.0, 238.0], 0.60, 0.70),
    ];
    let stops = [
        (0.0, [245.0, 243.0, 251.0]),
        (0.55, [238.0, 243.0, 250.0]),
        (1.0, [246.0, 241.0, 246.0]),
    ];
    let diag = (lw + lh) / 2f32.sqrt();
    RgbaImage::from_fn(w, h, |x, y| {
        let (lx, ly) = (x as f32 / scale, y as f32 / scale);
        let t = (((lx - lw / 2.0) + (ly - lh / 2.0)) / 2f32.sqrt() / diag + 0.5).clamp(0.0, 1.0);
        let (i, j) = if t < 0.55 { (0, 1) } else { (1, 2) };
        let k = (t - stops[i].0) / (stops[j].0 - stops[i].0);
        let mut c: [f32; 3] =
            std::array::from_fn(|n| stops[i].1[n] + (stops[j].1[n] - stops[i].1[n]) * k);
        for (rx, ry, cx, cy, rgb, alpha, end) in radials.iter().rev() {
            let d = (((lx - cx * lw) / rx).powi(2) + ((ly - cy * lh) / ry).powi(2)).sqrt();
            let a = alpha * (1.0 - d / end).max(0.0);
            for n in 0..3 {
                c[n] = c[n] * (1.0 - a) + rgb[n] * a;
            }
        }
        Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
    })
}

/// 四周补位：3×3 取色渐变上叠沿边 16 段边缘色（theme_picker.ts 的 edgeFill），边缘起伏大时只用取色渐变。
fn edge_fill(pic: &RgbaImage, mode: &Mode) -> RgbaImage {
    let (w, h) = (pic.width(), pic.height());
    let cover = matches!(mode, Mode::Cover);
    let (ow, oh) = if cover { (16, 8) } else { (8, 16) };
    let mut out = imageops::resize(
        &imageops::resize(pic, 3, 3, imageops::FilterType::Triangle),
        ow,
        oh,
        imageops::FilterType::Triangle,
    );
    let band = |x: u32, y: u32, bw: u32, bh: u32| {
        let s = imageops::crop_imm(pic, x, y, bw.max(1), bh.max(1)).to_image();
        if cover {
            imageops::resize(&s, 16, 1, imageops::FilterType::Triangle)
        } else {
            imageops::resize(&s, 1, 16, imageops::FilterType::Triangle)
        }
    };
    let b3 = |n: u32| (n as f32 * 0.03) as u32;
    let (a, b) = if cover {
        (band(0, 0, w, b3(h)), band(0, h - b3(h).max(1), w, b3(h)))
    } else {
        (band(0, 0, b3(w), h), band(w - b3(w).max(1), 0, b3(w), h))
    };
    let rough = |s: &RgbaImage| {
        let l: Vec<f32> = s
            .pixels()
            .map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0)
            .collect();
        l.windows(2).map(|p| (p[0] - p[1]).abs()).sum::<f32>() / (l.len() - 1) as f32
    };
    if rough(&a).max(rough(&b)) > 0.08 {
        return out;
    }
    let weights = if cover {
        [0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5]
    } else {
        [0.0, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5]
    };
    for (i, alpha) in weights.iter().enumerate() {
        let src = if i < 4 { &a } else { &b };
        for n in 0..16u32 {
            let (x, y) = if cover { (n, i as u32) } else { (i as u32, n) };
            let s = if cover {
                src.get_pixel(n, 0)
            } else {
                src.get_pixel(0, n)
            };
            let d = out.get_pixel_mut(x, y);
            for c in 0..3 {
                d[c] = (d[c] as f32 * (1.0 - alpha) + s[c] as f32 * alpha) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        adjusted_veil_for_style, compose_with, fractal_noise_tile, fractal_noise_tile_for,
        inspect, veil_at, BackdropStyle, Mode,
    };
    use image::{Rgba, RgbaImage};

    #[test]
    fn inspect_distinguishes_dark_colored_and_white_edges() {
        let dark = RgbaImage::from_pixel(48, 48, Rgba([20, 20, 25, 255]));
        let look_dark = inspect(&dark);
        assert!(look_dark.light < 0.15);
        assert!(!look_dark.white_edges);

        let white = RgbaImage::from_pixel(48, 48, Rgba([250, 250, 252, 255]));
        let look_white = inspect(&white);
        assert!(look_white.light > 0.95);
        assert!(look_white.white_edges);
    }

    #[test]
    fn dark_and_pastel_style_adjustments_match_ts() {
        let clear = veil_at(100.0);
        // 暗图（light=0.25）且非 pastel 时，面板白底和模糊被抬高保护深色文字可读性。
        let dark_eff = adjusted_veil_for_style(
            &clear,
            &BackdropStyle { focus: 30.0, pastel: false, tinted: false, light: 0.25 },
        );
        assert!(dark_eff.panel > 0.55);
        assert!(dark_eff.blur >= 11.5);

        // 内置柔光图（pastel）不触发暗图加厚且薄纱减半。
        let pastel_eff = adjusted_veil_for_style(
            &clear,
            &BackdropStyle { focus: 30.0, pastel: true, tinted: false, light: 0.25 },
        );
        assert!((pastel_eff.cover - clear.cover * 0.5).abs() < 1e-4);
        assert!((pastel_eff.panel - clear.panel).abs() < 1e-4);
    }

    #[test]
    fn cover_focus_and_tinted_figure_affect_composition() {
        // 顶部深红、底部亮青的 4:3 图在宽屏下测试 focus 竖直裁切位移
        let pic = RgbaImage::from_fn(120, 160, |_, y| {
            if y < 80 { Rgba([220, 20, 20, 255]) } else { Rgba([20, 220, 220, 255]) }
        });
        let veil = veil_at(100.0);
        let top_focus = compose_with(
            Some(&pic),
            &Mode::Cover,
            &veil,
            &BackdropStyle { focus: 0.0, pastel: false, tinted: false, light: 0.7 },
            120,
            60,
            1.0,
        );
        let bot_focus = compose_with(
            Some(&pic),
            &Mode::Cover,
            &veil,
            &BackdropStyle { focus: 100.0, pastel: false, tinted: false, light: 0.7 },
            120,
            60,
            1.0,
        );
        let c_top = top_focus.get_pixel(60, 30);
        let c_bot = bot_focus.get_pixel(60, 30);
        assert!(c_top[0] > c_top[2], "focus=0% 应偏上半红色区域");
        assert!(c_bot[2] > c_bot[0], "focus=100% 应偏下半青色区域");

        // tinted 立绘顶部 18% 渐隐到柔和浅底而非压暗
        let dark_fig = RgbaImage::from_pixel(100, 120, Rgba([40, 50, 90, 255]));
        let rendered = compose_with(
            Some(&dark_fig),
            &Mode::Figure,
            &veil,
            &BackdropStyle { focus: 30.0, pastel: false, tinted: true, light: 0.3 },
            200,
            120,
            1.0,
        );
        // 左侧空白会话区应接近柔和浅紫白而非黑块
        let left_bg = rendered.get_pixel(10, 60);
        assert!(left_bg[0] > 210 && left_bg[1] > 210 && left_bg[2] > 210);
    }

    #[test]
    fn noise_tile_matches_w3c_feturbulence_stats_and_stitches_seamlessly() {
        let tile = fractal_noise_tile();
        assert_eq!(tile.size, 160);
        assert_eq!(tile.pixels.len(), 160 * 160);
        assert!(tile.pixels.iter().all(|px| px.iter().all(|&v| (0.0..=1.0).contains(&v))));

        let n = tile.pixels.len() as f64;
        let mean: [f64; 4] = std::array::from_fn(|c| {
            tile.pixels.iter().map(|p| p[c] as f64).sum::<f64>() / n
        });
        let std: [f64; 4] = std::array::from_fn(|c| {
            let var = tile.pixels.iter().map(|p| (p[c] as f64 - mean[c]).powi(2)).sum::<f64>() / n;
            var.sqrt()
        });
        // Chromium SVG feTurbulence 实测：R/G/B mean≈186/255 (0.73), std≈20.5/255 (0.080), A mean≈0.50, std≈0.117
        for c in 0..3 {
            assert!((mean[c] - 0.73).abs() < 0.03, "ch{c} mean={}", mean[c]);
            assert!((std[c] - 0.080).abs() < 0.015, "ch{c} std={}", std[c]);
        }
        assert!((mean[3] - 0.50).abs() < 0.03, "alpha mean={}", mean[3]);
        assert!((std[3] - 0.117).abs() < 0.02, "alpha std={}", std[3]);

        let cov_rg: f64 = tile
            .pixels
            .iter()
            .map(|p| (p[0] as f64 - mean[0]) * (p[1] as f64 - mean[1]))
            .sum::<f64>()
            / n;
        let corr_rg = cov_rg / (std[0] * std[1]);
        assert!(corr_rg.abs() < 0.15, "R/G should be independent, corr={corr_rg}");

        // 缩放缓存：scale=1.25 边长 round(160*1.25)=200
        let scaled = fractal_noise_tile_for(1.25);
        assert_eq!(scaled.size, 200);
        assert_eq!(scaled.pixels.len(), 200 * 200);

        // stitchTiles 无缝性：跨右→左（s-1→0）与下→上（s-1→0）步长应和同相位邻步（0→1）接近且不高于内部平均步长
        for t in [&tile, &scaled] {
            let s = t.size;
            let interior_dx = (0..s)
                .flat_map(|y| (0..(s - 1)).map(move |x| (t.pixels[y * s + x][3] - t.pixels[y * s + x + 1][3]).abs()))
                .sum::<f32>()
                / (s * (s - 1)) as f32;
            let step0_dx = (0..s)
                .map(|y| (t.pixels[y * s][3] - t.pixels[y * s + 1][3]).abs())
                .sum::<f32>()
                / s as f32;
            let step0_dy = (0..s)
                .map(|x| (t.pixels[x][3] - t.pixels[s + x][3]).abs())
                .sum::<f32>()
                / s as f32;
            let seam_dx = (0..s)
                .map(|y| (t.pixels[y * s][3] - t.pixels[y * s + (s - 1)][3]).abs())
                .sum::<f32>()
                / s as f32;
            let seam_dy = (0..s)
                .map(|x| (t.pixels[x][3] - t.pixels[(s - 1) * s + x][3]).abs())
                .sum::<f32>()
                / s as f32;
            assert!(
                (seam_dx - step0_dx).abs() < 0.025 && seam_dx <= interior_dx * 1.15,
                "seam_dx={seam_dx} step0_dx={step0_dx} interior={interior_dx}"
            );
            assert!(
                (seam_dy - step0_dy).abs() < 0.025 && seam_dy <= interior_dx * 1.15,
                "seam_dy={seam_dy} step0_dy={step0_dy} interior={interior_dx}"
            );
        }
    }

    #[test]
    fn veil_matches_tongxi_stops() {
        let v = veil_at(50.0);
        assert!((v.panel - 0.44).abs() < 1e-6 && (v.blur - 12.0).abs() < 1e-6);
        let v = veil_at(100.0);
        assert!(v.figure.abs() < 1e-6 && (v.panel - 0.12).abs() < 1e-6);
    }

    #[test]
    fn panel_crop_has_panel_size() {
        let full = RgbaImage::from_pixel(200, 100, Rgba([100, 100, 100, 255]));
        let p = super::panel(&full, super::Rect { x: 10.0, y: 10.0, w: 50.0, h: 40.0 }, 2.0, 8.0, [0.3, 0.3, 0.3]);
        assert_eq!((p.width(), p.height()), (100, 80));
        let px = p.get_pixel(50, 40);
        assert!((px[0] as i32 - (100.0 * 0.7 + 255.0 * 0.3) as i32).abs() <= 3, "{px:?}");
    }

    #[test]
    fn compose_flat_bgra_handles_tiny_dimensions_and_swaps_rb() {
        let pic = RgbaImage::from_pixel(16, 16, Rgba([220, 40, 20, 255]));
        let veil = veil_at(50.0);
        let tiny = super::compose_flat_bgra(Some(&pic), &Mode::Cover, &veil, 1.0, 1.0, 252.0, 1.0);
        assert_eq!((tiny.width(), tiny.height()), (1, 1));

        let out = super::compose_flat_bgra(Some(&pic), &Mode::Cover, &veil, 400.0, 200.0, 252.0, 1.0);
        assert_eq!((out.width(), out.height()), (400, 200));
        let p = out.get_pixel(320, 100);
        assert!(p[2] > p[0], "expected BGRA channel order, got {p:?}");
    }

    #[test]
    fn plain_thumb_image_renders_soft_corner_gradients() {
        let img = super::plain_thumb_image(180, 120);
        assert_eq!((img.width(), img.height()), (180, 120));
        let top_left = img.get_pixel(36, 12);
        let bottom_right = img.get_pixel(162, 108);
        assert!(top_left[2] > top_left[0] && top_left[0] > top_left[1], "expected lavender tint at (20%,10%), got {top_left:?}");
        assert!(bottom_right[2] > bottom_right[1] && bottom_right[1] > bottom_right[0], "expected blue tint at (90%,90%), got {bottom_right:?}");
    }

    #[test]
    fn modal_backdrop_veil_is_heavier_and_blurs_seam() {
        let base = veil_at(50.0);
        let mv = super::modal_veil(&base);
        assert!(mv.blur >= base.blur + 18.0 && mv.blur >= 28.0);

        let pic = RgbaImage::from_fn(64, 32, |x, _| {
            if x < 32 { Rgba([220, 40, 20, 255]) } else { Rgba([20, 40, 220, 255]) }
        });
        let modal = super::compose_modal_flat_bgra_with(
            Some(&pic),
            &Mode::Cover,
            &base,
            &BackdropStyle::default(),
            200.0,
            100.0,
            100.0,
            1.0,
        );
        assert_eq!((modal.width(), modal.height()), (200, 100));
        // 中缝两侧对比度因重度模糊应明显小于未糊原色差
        let left = modal.get_pixel(95, 50);
        let right = modal.get_pixel(105, 50);
        assert!((left[0] as i32 - right[0] as i32).abs() < 120, "expected blurred seam, left={left:?} right={right:?}");
    }
}
