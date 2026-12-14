//! LaTeX 数学公式渲染与缓存（pulldown-latex 0.8.0 + formel 0.5.0 + NewCMMath-Regular.otf）。
//!
//! 字体来源与许可：
//! - `assets/NewCMMath-Regular.otf`（1,306,268 B，SHA256 D66AC1CC91C55C24D3636AE2DF1238076DEBDFF51841F9893FC5419CC2DF3DF7）
//! - 来源：CTAN `fonts/newcomputermodern`（`https://mirrors.ctan.org/fonts/newcomputermodern/otf/NewCMMath-Regular.otf`）
//! - 许可：GUST Font License 1.0（NewCM 字体族除 NewCM10-Regular/NewCMUncial*/NewCM*Devanagari 外均为 GUST 许可）
//! - 公式内 CJK（`\text{速度}` 等）：通过 `formel::host::CompositeFont` 挂载系统字体（`msyh.ttc` 优先，回退 `simsun.ttc`/`simhei.ttf`），
//!   以 `ttf-parser` 读取字形度量与 SVG 轮廓，避免静默留白。

use std::{
    cell::RefCell,
    collections::HashMap,
    fmt::Write as _,
    ops::RangeInclusive,
    sync::{Arc, OnceLock},
};

use formel::{
    host::{
        CompositeFont, CornerPosition, Extents, FontFace, MathConstant, MathFont, MathGlyph,
        MathStyle, ShapeOptions, UnicodeRanges, Vector,
    },
    mathmlparser,
    shaper::Shaper,
    standalone::StyleOptions,
    svg_renderer::{self, A11y, Fit, Flags, GlyphOutlines, DEFAULT_MARGIN_EM},
};
use gpui_kit::{Hsla, Image, ImageFormat, ImageSource, Rgba};
use pulldown_latex::{config::DisplayMode, Parser, RenderConfig, Storage};

const NEW_CM_MATH: &[u8] = include_bytes!("../assets/NewCMMath-Regular.otf");

const CJK_FONT_PATHS: &[&str] = &[
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\simsun.ttc",
    r"C:\Windows\Fonts\simhei.ttf",
];

const CJK_RANGES: &[RangeInclusive<u32>] = &[
    0x2E80..=0x2EFF,   // CJK Radicals Supplement
    0x3000..=0x303F,   // CJK Symbols and Punctuation
    0x3040..=0x309F,   // Hiragana
    0x30A0..=0x30FF,   // Katakana
    0x3100..=0x312F,   // Bopomofo
    0x3200..=0x32FF,   // Enclosed CJK Letters and Months
    0x3400..=0x4DBF,   // CJK Unified Ideographs Extension A
    0x4E00..=0x9FFF,   // CJK Unified Ideographs
    0xF900..=0xFAFF,   // CJK Compatibility Ideographs
    0xFE10..=0xFE1F,   // Vertical Forms
    0xFE30..=0xFE6F,   // CJK Compatibility Forms / Small Form Variants
    0xFF00..=0xFFEF,   // Halfwidth and Fullwidth Forms
    0x20000..=0x2FA1F, // CJK Extension B..F & Supplement
];

const MAX_CACHE_ENTRIES: usize = 512;

/// 网页版 `.katex { font-size: 1.05em }` 对照比例。
pub const MATH_FONT_RATIO: f32 = 1.05;

#[derive(Clone)]
pub struct RenderedFormula {
    pub image: ImageSource,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

pub struct MathSvg {
    pub svg: String,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    tex: String,
    display: bool,
    size_centipx: u32,
    color_rgba: u32,
}

static CJK_BYTES: OnceLock<Option<&'static [u8]>> = OnceLock::new();

fn load_cjk_font_bytes() -> Option<&'static [u8]> {
    *CJK_BYTES.get_or_init(|| {
        for path in CJK_FONT_PATHS {
            if let Ok(bytes) = std::fs::read(path) {
                if ttf_parser::Face::parse(&bytes, 0).is_ok() {
                    return Some(Box::leak(bytes.into_boxed_slice()));
                }
            }
        }
        None
    })
}

struct CjkFace {
    data: &'static [u8],
}

impl CjkFace {
    fn face(&self) -> ttf_parser::Face<'static> {
        ttf_parser::Face::parse(self.data, 0).expect("validated CJK font face")
    }

    fn glyph_metrics(&self, face: &ttf_parser::Face<'_>, gid_u32: u32, cluster: u32) -> MathGlyph {
        let Ok(gid_u16) = u16::try_from(gid_u32) else {
            return MathGlyph::default();
        };
        let gid = ttf_parser::GlyphId(gid_u16);
        let advance_width = face.glyph_hor_advance(gid).map(i32::from).unwrap_or(0);
        let extents = match face.glyph_bounding_box(gid) {
            Some(bb) => Extents {
                left_side_bearing: i32::from(bb.x_min),
                width: i32::from(bb.x_max) - i32::from(bb.x_min),
                ascent: i32::from(bb.y_max),
                descent: -i32::from(bb.y_min),
            },
            None => Extents::default(),
        };
        MathGlyph {
            glyph_code: gid_u32,
            cluster,
            offset: Vector::default(),
            advance_width,
            extents,
            italic_correction: 0,
            top_accent_attachment: advance_width / 2,
        }
    }
}

struct TtfPathSink<'a> {
    out: &'a mut String,
}

impl<'a> TtfPathSink<'a> {
    fn push_num(&mut self, v: f32) {
        let r = v.round();
        if (v - r).abs() < 0.01 {
            let _ = write!(self.out, "{}", r as i32);
        } else {
            let _ = write!(self.out, "{v:.2}");
        }
    }

    fn cmd(&mut self, op: char, coords: &[f32]) {
        self.out.push(op);
        for (i, &c) in coords.iter().enumerate() {
            if i > 0 {
                self.out.push(' ');
            }
            self.push_num(c);
        }
    }
}

impl ttf_parser::OutlineBuilder for TtfPathSink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.cmd('M', &[x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.cmd('L', &[x, y]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.cmd('Q', &[x1, y1, x, y]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.cmd('C', &[x1, y1, x2, y2, x, y]);
    }
    fn close(&mut self) {
        self.out.push('Z');
    }
}

impl MathFont for CjkFace {
    fn units_per_em(&self) -> u32 {
        u32::from(self.face().units_per_em())
    }

    fn constant(&self, _c: MathConstant) -> i32 {
        0
    }

    fn shape(&self, text: &str, _options: ShapeOptions) -> Vec<MathGlyph> {
        let face = self.face();
        text.char_indices()
            .map(|(byte, ch)| {
                let gid = face.glyph_index(ch).map_or(0, |g| u32::from(g.0));
                self.glyph_metrics(&face, gid, byte as u32)
            })
            .collect()
    }

    fn glyph(&self, glyph: u32, _options: ShapeOptions) -> MathGlyph {
        let face = self.face();
        self.glyph_metrics(&face, glyph, 0)
    }

    fn has_glyph(&self, c: char) -> bool {
        self.face().glyph_index(c).is_some_and(|g| g.0 != 0)
    }

    fn is_stretchable(&self, _glyph: u32, _horizontal: bool) -> bool {
        false
    }

    fn stretch(
        &self,
        glyph: u32,
        _horizontal: bool,
        _target_size: i32,
        options: ShapeOptions,
    ) -> Vec<(Vector<i32>, MathGlyph)> {
        vec![(Vector::default(), self.glyph(glyph, options))]
    }

    fn math_kerning(&self, _glyph: u32, _corner: CornerPosition, _correction_height: i32) -> i32 {
        0
    }
}

impl GlyphOutlines for CjkFace {
    fn glyph_path(&self, glyph: u32) -> (String, f32) {
        let mut out = String::new();
        let scale = self.write_glyph_path(glyph, &mut out);
        (out, scale)
    }

    fn write_glyph_path(&self, glyph: u32, out: &mut String) -> f32 {
        let Ok(gid_u16) = u16::try_from(glyph) else {
            return 1.0;
        };
        let face = self.face();
        let start = out.len();
        let mut sink = TtfPathSink { out };
        if face.outline_glyph(ttf_parser::GlyphId(gid_u16), &mut sink).is_none() {
            out.truncate(start);
        }
        1.0
    }
}

enum FontMember {
    Primary(Shaper),
    Cjk(CjkFace),
}

impl MathFont for FontMember {
    fn units_per_em(&self) -> u32 {
        match self {
            FontMember::Primary(s) => s.units_per_em(),
            FontMember::Cjk(c) => c.units_per_em(),
        }
    }

    fn x_height(&self) -> Option<i32> {
        match self {
            FontMember::Primary(s) => s.x_height(),
            FontMember::Cjk(c) => c.x_height(),
        }
    }

    fn constant(&self, c: MathConstant) -> i32 {
        match self {
            FontMember::Primary(s) => s.constant(c),
            FontMember::Cjk(f) => f.constant(c),
        }
    }

    fn shape(&self, text: &str, options: ShapeOptions) -> Vec<MathGlyph> {
        match self {
            FontMember::Primary(s) => s.shape(text, options),
            FontMember::Cjk(f) => f.shape(text, options),
        }
    }

    fn glyph(&self, glyph: u32, options: ShapeOptions) -> MathGlyph {
        match self {
            FontMember::Primary(s) => s.glyph(glyph, options),
            FontMember::Cjk(f) => f.glyph(glyph, options),
        }
    }

    fn has_glyph(&self, c: char) -> bool {
        match self {
            FontMember::Primary(s) => s.has_glyph(c),
            FontMember::Cjk(f) => f.has_glyph(c),
        }
    }

    fn is_stretchable(&self, glyph: u32, horizontal: bool) -> bool {
        match self {
            FontMember::Primary(s) => s.is_stretchable(glyph, horizontal),
            FontMember::Cjk(f) => f.is_stretchable(glyph, horizontal),
        }
    }

    fn stretch(
        &self,
        glyph: u32,
        horizontal: bool,
        target_size: i32,
        options: ShapeOptions,
    ) -> Vec<(Vector<i32>, MathGlyph)> {
        match self {
            FontMember::Primary(s) => s.stretch(glyph, horizontal, target_size, options),
            FontMember::Cjk(f) => f.stretch(glyph, horizontal, target_size, options),
        }
    }

    fn math_kerning(&self, glyph: u32, corner: CornerPosition, correction_height: i32) -> i32 {
        match self {
            FontMember::Primary(s) => s.math_kerning(glyph, corner, correction_height),
            FontMember::Cjk(f) => f.math_kerning(glyph, corner, correction_height),
        }
    }
}

impl GlyphOutlines for FontMember {
    fn glyph_path(&self, glyph: u32) -> (String, f32) {
        match self {
            FontMember::Primary(s) => s.glyph_path(glyph),
            FontMember::Cjk(f) => f.glyph_path(glyph),
        }
    }

    fn write_glyph_path(&self, glyph: u32, out: &mut String) -> f32 {
        match self {
            FontMember::Primary(s) => s.write_glyph_path(glyph, out),
            FontMember::Cjk(f) => f.write_glyph_path(glyph, out),
        }
    }
}

fn init_plain_engine() -> CompositeFont<FontMember> {
    let primary = Shaper::from_static(NEW_CM_MATH, 0).expect("embedded NewCMMath-Regular.otf");
    CompositeFont::new(vec![FontFace::new(FontMember::Primary(primary))], 0)
        .expect("primary math font")
}

fn init_cjk_engine() -> Option<CompositeFont<FontMember>> {
    // 懒加载触发点：仅当公式包含 CJK 字符时才读取约 20MB 系统中文字体并缓存复用。
    let cjk_bytes = load_cjk_font_bytes()?;
    let primary = Shaper::from_static(NEW_CM_MATH, 0).expect("embedded NewCMMath-Regular.otf");
    let cjk_face = FontFace::new(FontMember::Cjk(CjkFace { data: cjk_bytes }))
        .unicode_ranges(UnicodeRanges::new(CJK_RANGES.iter().cloned()))
        .size_adjust(0.95);
    let primary_face = FontFace::new(FontMember::Primary(primary));
    Some(
        CompositeFont::new(vec![cjk_face, primary_face], 1)
            .expect("composite math + CJK font"),
    )
}

thread_local! {
    static PLAIN_ENGINE: RefCell<Option<CompositeFont<FontMember>>> = const { RefCell::new(None) };
    static CJK_ENGINE: RefCell<Option<Option<CompositeFont<FontMember>>>> = const { RefCell::new(None) };
    static FORMULA_CACHE: RefCell<HashMap<CacheKey, Option<RenderedFormula>>> = RefCell::new(HashMap::new());
}

fn with_engine<R>(need_cjk: bool, f: impl FnOnce(&CompositeFont<FontMember>) -> Option<R>) -> Option<R> {
    if need_cjk {
        CJK_ENGINE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let engine = borrow.get_or_insert_with(init_cjk_engine);
            // 无系统 CJK 字体时绝不静默留空，直接返回 None 回退原文。
            engine.as_ref().and_then(f)
        })
    } else {
        PLAIN_ENGINE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let engine = borrow.get_or_insert_with(init_plain_engine);
            f(engine)
        })
    }
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        let cp = c as u32;
        CJK_RANGES.iter().any(|r| r.contains(&cp))
    })
}

fn color_to_rgba_u32(color: Hsla) -> (u32, String, f32) {
    let rgba: Rgba = color.into();
    let r = (rgba.r * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = (rgba.g * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (rgba.b * 255.0).round().clamp(0.0, 255.0) as u8;
    let a_u8 = (rgba.a * 255.0).round().clamp(0.0, 255.0) as u8;
    let packed = (u32::from(r) << 24) | (u32::from(g) << 16) | (u32::from(b) << 8) | u32::from(a_u8);
    (packed, format!("#{r:02x}{g:02x}{b:02x}"), rgba.a.clamp(0.0, 1.0))
}

fn apply_svg_color_and_size(raw: String, width: f32, height: f32, hex: &str, alpha: f32) -> String {
    let fill_attr = if alpha < 0.999 {
        format!("fill=\"{hex}\" fill-opacity=\"{alpha:.3}\"")
    } else {
        format!("fill=\"{hex}\"")
    };
    let stroke_attr = if alpha < 0.999 {
        format!("stroke=\"{hex}\" stroke-opacity=\"{alpha:.3}\"")
    } else {
        format!("stroke=\"{hex}\"")
    };
    let mut out = raw
        .replace("fill=\"black\"", &fill_attr)
        .replace("stroke=\"black\"", &stroke_attr);
    // 为 resvg/gpui 明确写出 px 宽高，避免落入无宽高 SVG 尺寸歧义。
    if let Some(gt) = out.find('>') {
        let dims = format!(" width=\"{width:.3}\" height=\"{height:.3}\"");
        out.insert_str(gt, &dims);
    }
    out
}

/// 修正 pulldown-latex 0.8.0 在「前导原子 + 算子名 + 上/下标」（如 `p(x_i)\log_2`）时的 MathML 缺陷：
/// `Content::Function` 会在写入 `<mi>log</mi>` 前先吐 `<mspace width="0.1667em" />`，但此时外层 `<msub>` 已打开，
/// 导致 `<mspace>` 误占第 0 子节点（base）、`log` 落入第 1 子节点（subscript 字号缩小且下沉）、`2` 落入第 2 子节点。
/// 将紧跟脚本开标签后的 `<mspace width="0.1667em" />` 提到脚本标签外面即可恢复正常字号与上下标位置。
fn fix_pulldown_script_mspace(mut mathml: String) -> String {
    const MSPACE: &str = "<mspace width=\"0.1667em\" />";
    const TAGS: &[&str] = &["<msub", "<msup", "<msubsup", "<munder", "<mover", "<munderover"];
    loop {
        let mut changed = false;
        let mut search_from = 0;
        while let Some(rel) = mathml[search_from..].find(MSPACE) {
            let ms_start = search_from + rel;
            let prefix = &mathml[..ms_start];
            if let Some(tag_start) = prefix.rfind('<') {
                let open_tag = &prefix[tag_start..];
                if open_tag.ends_with('>')
                    && TAGS.iter().any(|t| {
                        open_tag.starts_with(t)
                            && open_tag
                                .as_bytes()
                                .get(t.len())
                                .is_some_and(|b| matches!(b, b'>' | b' '))
                    })
                {
                    let tag_owned = open_tag.to_string();
                    let ms_end = ms_start + MSPACE.len();
                    mathml.replace_range(tag_start..ms_end, &format!("{MSPACE}{tag_owned}"));
                    changed = true;
                    break;
                }
            }
            search_from = ms_start + MSPACE.len();
        }
        if !changed {
            break;
        }
    }
    mathml
}

/// 将 LaTeX 公式排版并渲染为带像素尺寸与基线信息的 SVG；出错或为空时返回 `None`（由调用方回退原文）。
pub fn render_math_svg(tex: &str, display: bool, body_size: f32, color: Hsla) -> Option<MathSvg> {
    let trimmed = tex.trim();
    if trimmed.is_empty() {
        return None;
    }
    let math_px = (body_size * MATH_FONT_RATIO).max(8.0);
    let need_cjk = contains_cjk(trimmed);
    with_engine(need_cjk, |font| {
        let storage = Storage::new();
        let config = RenderConfig {
            display_mode: if display {
                DisplayMode::Block
            } else {
                DisplayMode::Inline
            },
            ..Default::default()
        };
        let mut mathml = String::new();
        let mut parse_err = false;
        let events = Parser::new(trimmed, &storage).inspect(|r| {
            if r.is_err() {
                parse_err = true;
            }
        });
        pulldown_latex::push_mathml(&mut mathml, events, config).ok()?;
        if parse_err || mathml.contains("<merror") {
            return None;
        }
        let mathml = fix_pulldown_script_mspace(mathml);
        let document = mathmlparser::parse(mathml.as_bytes()).ok()?;
        let root_id = document.root()?;
        let options = StyleOptions {
            font_size: math_px,
            math_style: if display {
                MathStyle::Normal
            } else {
                MathStyle::Compact
            },
            ..Default::default()
        };
        let typeset = formel::layout(&document, font, options);
        let root_layout = typeset.layouts.get(&root_id)?;
        let margin = (DEFAULT_MARGIN_EM * math_px).max(0.5);
        let view = svg_renderer::view_box(root_layout, margin);
        let width = view.size.width;
        let height = view.size.height;
        if !(width.is_finite() && height.is_finite() && width > 0.5 && height > 0.5) {
            return None;
        }
        let baseline = root_layout.baseline + margin;
        let depth = (height - baseline).max(0.0);

        let flags = Flags {
            text_layer: false,
            margin,
            font_size: None,
            fit: Fit::Ink,
            ..Default::default()
        };
        let raw_svg = svg_renderer::render_to_string_with(
            &document,
            &typeset.layouts,
            font,
            font.units_per_em() as f32,
            flags,
            A11y::NONE,
        );
        if !raw_svg.contains("<path") && !raw_svg.contains("<rect") && !raw_svg.contains("<line") {
            return None;
        }
        let (_, hex, alpha) = color_to_rgba_u32(color);
        let svg = apply_svg_color_and_size(raw_svg, width, height, &hex, alpha);
        Some(MathSvg {
            svg,
            width,
            height,
            depth,
        })
    })
}

/// 渲染并缓存一条公式（缓存键：源码、行内/块级、字号、颜色）。失败返回 `None`。
pub fn render_math(tex: &str, display: bool, body_size: f32, color: Hsla) -> Option<RenderedFormula> {
    let trimmed = tex.trim();
    if trimmed.is_empty() {
        return None;
    }
    let math_px = (body_size * MATH_FONT_RATIO).max(8.0);
    let (color_rgba, _, _) = color_to_rgba_u32(color);
    let key = CacheKey {
        tex: trimmed.to_string(),
        display,
        size_centipx: (math_px * 100.0).round() as u32,
        color_rgba,
    };
    if let Some(cached) = FORMULA_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return cached;
    }
    let rendered = render_math_svg(trimmed, display, body_size, color).map(|m| {
        let img = Image::from_bytes(ImageFormat::Svg, m.svg.into_bytes());
        RenderedFormula {
            image: ImageSource::Image(Arc::new(img)),
            width: m.width,
            height: m.height,
            depth: m.depth,
        }
    });
    FORMULA_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, rendered.clone());
    });
    rendered
}

/// 估算 `Paragraph` 同一字号/行高下的基线到底部距离，让行内公式 `img` 与相邻文字基线对齐。
pub fn estimated_text_descent(size: f32, line_height: f32) -> f32 {
    // Windows 正文字体（Microsoft YaHei / Segoe UI）约 ascent≈0.88*size, descent≈0.22*size。
    let asc = size * 0.88;
    let desc = size * 0.22;
    ((line_height - (asc + desc)) * 0.5 + desc).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::{render_math, render_math_svg};
    use gpui_kit::{rgb, Hsla};

    fn ink() -> Hsla {
        rgb(0x39404f).into()
    }

    #[test]
    fn renders_all_seven_spec_formulas_to_nonempty_svg() {
        let cases: &[(&str, bool)] = &[
            (r"E=mc^2", false),
            (r"\frac{a}{b}+\sqrt{x^2+y^2}", false),
            (r"\sum_{i=1}^{n} i = \frac{n(n+1)}{2}", true),
            (r"\begin{pmatrix}1&2\\3&4\end{pmatrix}", false),
            (r"\int_0^\infty e^{-x^2}dx=\frac{\sqrt\pi}{2}", true),
            (r"v=\frac{\Delta x}{\Delta t}", false),
            (r"\text{速度 } v=\frac{\Delta x}{\Delta t}", false),
        ];
        for &(tex, display) in cases {
            let res = render_math_svg(tex, display, 15.0, ink())
                .unwrap_or_else(|| panic!("formula failed: {tex}"));
            assert!(res.width > 1.0 && res.height > 1.0, "empty bounds for {tex}");
            assert!(res.svg.contains("#39404f"), "missing text color fill in {tex}");
            assert!(
                res.svg.contains("<path"),
                "expected SVG paths for {tex}: {}",
                res.svg
            );
            // 验证 resvg 可无误解析该 SVG
            let tree = resvg::usvg::Tree::from_str(&res.svg, &resvg::usvg::Options::default())
                .unwrap_or_else(|e| panic!("resvg parse failed for {tex}: {e}"));
            assert!(tree.size().width() > 1.0 && tree.size().height() > 1.0);
        }
    }

    #[test]
    fn cjk_formula_draws_non_empty_chinese_glyph_ink() {
        // 07 `\text{速度 } v=\frac{\Delta x}{\Delta t}` 与纯中文 `\text{速度}` 的左侧中文必须有真实墨迹，不许静默留空。
        let mixed = render_math_svg(r"\text{速度 } v=\frac{\Delta x}{\Delta t}", false, 15.0, ink())
            .expect("07 mixed CJK+math must render");
        let pure_cjk = render_math_svg(r"\text{速度}", false, 15.0, ink())
            .expect("pure CJK text inside formula must render");

        let raster_ink = |svg: &str| -> (u32, u32, u32, u32) {
            let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
            let sz = tree.size();
            let w = (sz.width() * 2.0).ceil() as u32;
            let h = (sz.height() * 2.0).ceil() as u32;
            let mut pixmap = resvg::tiny_skia::Pixmap::new(w.max(1), h.max(1)).unwrap();
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(2.0, 2.0), &mut pixmap.as_mut());
            let mut x0 = u32::MAX;
            let (mut y0, mut x1, mut y1) = (u32::MAX, 0u32, 0u32);
            for (i, px) in pixmap.pixels().iter().enumerate() {
                if px.alpha() > 10 {
                    let x = i as u32 % w;
                    let y = i as u32 / w;
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
            (x0, y0, x1, y1)
        };

        let cjk_bbox = raster_ink(&pure_cjk.svg);
        assert!(cjk_bbox.0 < cjk_bbox.2 && cjk_bbox.1 < cjk_bbox.3, "pure CJK formula has zero ink");

        let mixed_bbox = raster_ink(&mixed.svg);
        // 左侧「速度」就在最左端（未接回退时 x0 会跳到 20px+ 后的 v= 位置）
        assert!(mixed_bbox.0 < 8, "expected left CJK ink in mixed formula, got x0={}", mixed_bbox.0);
    }

    #[test]
    fn invalid_or_empty_formula_returns_none_and_cache_works() {
        assert!(render_math("", false, 15.0, ink()).is_none());
        assert!(render_math("   ", true, 15.0, ink()).is_none());
        assert!(render_math(r"\frac{1}{", false, 15.0, ink()).is_none());
        assert!(render_math(r"\unknownmacro{x}", false, 15.0, ink()).is_none());
        // 缓存二次命中同样返回 Some
        let a = render_math("E=mc^2", false, 15.0, ink()).expect("cached 1");
        let b = render_math("E=mc^2", false, 15.0, ink()).expect("cached 2");
        assert!((a.width - b.width).abs() < 0.01 && (a.height - b.height).abs() < 0.01);
    }

    #[test]
    fn non_cjk_formulas_do_not_trigger_cjk_font_lazy_load() {
        let plain_ready = || super::PLAIN_ENGINE.with(|c| c.borrow().is_some());
        let cjk_ready = || super::CJK_ENGINE.with(|c| c.borrow().is_some());

        assert!(!plain_ready() && !cjk_ready());
        assert!(render_math_svg("E=mc^2", false, 15.0, ink()).is_some());
        assert!(render_math_svg(r"\frac{a}{b}+\sqrt{x^2+y^2}", false, 15.0, ink()).is_some());
        assert!(render_math_svg(r"\int_0^\infty e^{-x^2}dx=\frac{\sqrt\pi}{2}", true, 15.0, ink()).is_some());

        // 只渲染纯英文/符号公式后：纯 NewCM 引擎已就绪，CJK 回退引擎与系统字体均未被加载
        assert!(plain_ready());
        assert!(!cjk_ready());

        // 首次遇到含中文公式时才懒加载 CJK 回退引擎并填充全局字节缓存
        assert!(render_math_svg(r"\text{速度 } v=\frac{\Delta x}{\Delta t}", false, 15.0, ink()).is_some());
        assert!(cjk_ready());
        assert!(super::CJK_BYTES.get().is_some());
    }

    #[test]
    fn function_operators_with_preceding_atom_and_scripts_keep_body_size() {
        // 1) 验证 MathML 修正把 <mspace> 提到 <msub>/<munder>/<msup> 外，不再把算子名挤进下标槽
        let tex = r"H(X) = -\sum_{i=1}^{n} p(x_i)\log_2 p(x_i)";
        let storage = pulldown_latex::Storage::new();
        let mut raw_mathml = String::new();
        pulldown_latex::push_mathml(
            &mut raw_mathml,
            pulldown_latex::Parser::new(tex, &storage),
            pulldown_latex::RenderConfig {
                display_mode: pulldown_latex::config::DisplayMode::Block,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            raw_mathml.contains("<msub><mspace"),
            "expected pulldown-latex bug pattern in raw MathML: {raw_mathml}"
        );
        let fixed = super::fix_pulldown_script_mspace(raw_mathml);
        assert!(
            !fixed.contains("<msub><mspace") && fixed.contains("<mspace width=\"0.1667em\" /><msub><mi>log</mi><mn>2</mn></msub>"),
            "fixed MathML unexpected: {fixed}"
        );

        // 2) 用 formel 实测 `\log_2` 独立 vs `p(x_i)\log_2` 的 `log` 与下标 `2` 像素位置：下标 `2` 必须下沉、且整体宽高与独立 `\log_2` 一致
        let solo = render_math_svg(r"\log_2 p", true, 15.0, ink()).expect("solo log_2");
        let full = render_math_svg(tex, true, 15.0, ink()).expect("entropy formula");
        assert!(full.width > 100.0 && full.height > 20.0);

        // 独立 `\log_2` 与前接原子 `p\log_2` 的 <path> 高度/字体大小应一致（`log` 的字形高度不会缩小成脚标 0.7×）
        let tree_solo = resvg::usvg::Tree::from_str(&solo.svg, &resvg::usvg::Options::default()).unwrap();
        let tree_full = resvg::usvg::Tree::from_str(
            &render_math_svg(r"p\log_2", true, 15.0, ink()).unwrap().svg,
            &resvg::usvg::Options::default(),
        )
        .unwrap();
        // `p\log_2` 高度与 `\log_2 p` 高度相近（未修前 `log2` 整体缩小并掉出正常基线对齐）
        assert!((tree_full.size().height() - tree_solo.size().height()).abs() < 3.0);

        // 3) 自查同类算子名（含前导原子 + 上下标）均可正确修出且可被 resvg 解析
        for (op_tex, display) in [
            (r"a\sin x", false),
            (r"a\sin^2 x", false),
            (r"a\lim_{n\to\infty} x_n", true),
            (r"a\max_i x_i", true),
            (r"a\operatorname{tr}(A)", false),
            (r"a\operatorname{tr}_V(A)", true),
        ] {
            let svg = render_math_svg(op_tex, display, 15.0, ink())
                .unwrap_or_else(|| panic!("operator failed: {op_tex}"));
            let tree = resvg::usvg::Tree::from_str(&svg.svg, &resvg::usvg::Options::default())
                .unwrap_or_else(|e| panic!("resvg parse failed for {op_tex}: {e}"));
            assert!(tree.size().width() > 5.0 && tree.size().height() > 5.0);
        }
    }
}
