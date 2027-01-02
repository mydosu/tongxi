//! 主题与背景：src/theme_picker.ts + src/accent.ts 的 GPUI 迁移。
//! 内置柔光背景（5 张柔光 + 素净纯色）、自定义背景（list_backgrounds / add_background / remove_background /
//! set_background_mode / set_background_focus）、浓淡滑条（0~100）、画面位置滑条（0~100）、强调色计算，
//! 切换主题时实时写入 prefs（hub.theme）并刷新 Hub 窗口背景（backdrop.rs）。

use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use base64::Engine;
use gpui_kit::{prelude::FluentBuilder as _, *};
use image::{imageops, DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    backdrop::{self, BackdropStyle, Mode},
    prefs,
    transport::invoke,
    types::Background,
    ui::{self, primary_button},
    Hub,
};

pub const THEME_PREF_KEY: &str = "hub.theme";
pub const DEFAULT_HUE: f32 = 248.0;

#[derive(Clone, Copy, Debug)]
pub struct BuiltinTheme {
    pub id: &'static str,
    pub name: &'static str,
    pub plain: bool,
    pub image_bytes: &'static [u8],
    pub thumb_bytes: &'static [u8],
}

pub const BUILTIN_THEMES: [BuiltinTheme; 6] = [
    BuiltinTheme {
        id: "chenwu",
        name: "晨雾",
        plain: false,
        image_bytes: include_bytes!("../../src/assets/themes/chenwu.webp"),
        thumb_bytes: include_bytes!("../../src/assets/themes/chenwu-thumb.webp"),
    },
    BuiltinTheme {
        id: "bohe",
        name: "薄荷",
        plain: false,
        image_bytes: include_bytes!("../../src/assets/themes/bohe.webp"),
        thumb_bytes: include_bytes!("../../src/assets/themes/bohe-thumb.webp"),
    },
    BuiltinTheme {
        id: "xingguang",
        name: "杏光",
        plain: false,
        image_bytes: include_bytes!("../../src/assets/themes/xingguang.webp"),
        thumb_bytes: include_bytes!("../../src/assets/themes/xingguang-thumb.webp"),
    },
    BuiltinTheme {
        id: "haiyan",
        name: "海盐",
        plain: false,
        image_bytes: include_bytes!("../../src/assets/themes/haiyan.webp"),
        thumb_bytes: include_bytes!("../../src/assets/themes/haiyan-thumb.webp"),
    },
    BuiltinTheme {
        id: "muzi",
        name: "暮紫",
        plain: false,
        image_bytes: include_bytes!("../../src/assets/themes/muzi.webp"),
        thumb_bytes: include_bytes!("../../src/assets/themes/muzi-thumb.webp"),
    },
    BuiltinTheme {
        id: "plain",
        name: "素净",
        plain: true,
        image_bytes: &[],
        thumb_bytes: &[],
    },
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeChoice {
    pub id: String,
    pub veil: f32,
}

impl Default for ThemeChoice {
    fn default() -> Self {
        Self { id: "chenwu".into(), veil: 50.0 }
    }
}

/// 解析 hub.theme 偏好（兼容旧版档位字符串 soft / medium / clear）。
pub fn parse_saved_choice(raw: Option<&str>) -> ThemeChoice {
    let Some(raw) = raw else { return ThemeChoice::default() };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return ThemeChoice::default();
    };
    let id = val["id"].as_str().filter(|s| !s.is_empty()).unwrap_or("chenwu").to_string();
    let veil = if let Some(n) = val["veil"].as_f64() {
        n as f32
    } else {
        match val["veil"].as_str() {
            Some("soft") => 0.0,
            Some("medium") => 50.0,
            Some("clear") => 100.0,
            _ => 50.0,
        }
    };
    ThemeChoice {
        id,
        veil: if veil.is_finite() { veil.clamp(0.0, 100.0) } else { 50.0 },
    }
}

pub fn load_saved_choice() -> ThemeChoice {
    let choice = parse_saved_choice(prefs::get(THEME_PREF_KEY).as_deref());
    let is_pastel = !choice.id.starts_with("custom:") && choice.id != "plain";
    backdrop::set_active_style(BackdropStyle {
        focus: 30.0,
        pastel: is_pastel,
        tinted: false,
        light: 1.0,
    });
    choice
}

pub fn save_choice(choice: &ThemeChoice) {
    if let Ok(json) = serde_json::to_string(choice) {
        prefs::set(THEME_PREF_KEY, &json);
    }
}

/// accent.ts 的 buttonColors(hue)：`hsl(hue, 34%, 64%)` 与 hover `hsl(hue, 34%, 58%)`。
pub fn button_colors(hue: f32) -> (Hsla, Hsla) {
    let h = (hue.rem_euclid(360.0)) / 360.0;
    (hsla(h, 0.34, 0.64, 1.0), hsla(h, 0.34, 0.58, 1.0))
}

/// 浓淡档位名：0..25 淡雅，25..75 适中，75..100 清晰。
#[allow(dead_code)]
pub fn veil_label(veil: f32) -> &'static str {
    if veil >= 75.0 {
        "清晰"
    } else if veil < 25.0 {
        "淡雅"
    } else {
        "适中"
    }
}

pub fn builtin_picture(id: &str) -> Option<RgbaImage> {
    let theme = BUILTIN_THEMES.iter().find(|t| t.id == id)?;
    if theme.plain || theme.image_bytes.is_empty() {
        return None;
    }
    image::load_from_memory(theme.image_bytes).ok().map(|i| i.to_rgba8())
}

/// 判断 48×48 缩略图左右上三边是否接近白色（theme_picker.ts look().whiteEdges）。
pub fn has_white_edges(picture: &RgbaImage) -> bool {
    let small = imageops::resize(picture, 48, 48, imageops::FilterType::Triangle);
    let mut edge = 0.0f64;
    let mut edges = 0usize;
    for y in 0..48 {
        for x in 0..48 {
            if x == 0 || x == 47 || y == 0 {
                let p = small.get_pixel(x, y);
                let alpha = p[3] as f64 / 255.0;
                let min_rgb = p[0].min(p[1]).min(p[2]) as f64 / 255.0;
                edge += min_rgb * alpha + (1.0 - alpha);
                edges += 1;
            }
        }
    }
    edges > 0 && (edge / edges as f64) > 0.88
}

/// 判断导入图片默认显示方式：白底竖图当立绘，其余铺满（theme_picker.ts compress）。
pub fn detect_import_mode(picture: &RgbaImage) -> &'static str {
    if (picture.height() as f64) > (picture.width() as f64) * 1.15 && has_white_edges(picture) {
        "figure"
    } else {
        "cover"
    }
}

fn encode_image_data_url(img: &DynamicImage, max_bytes: usize) -> Result<String, String> {
    let mut buf = Vec::new();
    if img.write_to(&mut Cursor::new(&mut buf), ImageFormat::WebP).is_ok() {
        let encoded = format!("data:image/webp;base64,{}", base64::engine::general_purpose::STANDARD.encode(&buf));
        if encoded.len() <= max_bytes {
            return Ok(encoded);
        }
    }
    for quality in [82u8, 68, 52] {
        buf.clear();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
        enc.encode_image(&img.to_rgb8()).map_err(|e| format!("图片编码失败：{e}"))?;
        let encoded = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&buf));
        if encoded.len() <= max_bytes {
            return Ok(encoded);
        }
    }
    Err("图片过大，无法压缩到 8MB 以内".into())
}

/// 读本地图片并生成主图 + 360×240 缩略图（theme_picker.ts compress）。
pub fn prepare_import_image(path: &PathBuf) -> Result<(String, String, &'static str), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let lower = name.to_lowercase();
    let img = image::open(path).map_err(|_| {
        if lower.ends_with(".heic") || lower.ends_with(".heif") {
            "HEIC 格式读不了，请先转成 JPG / PNG / WebP".to_string()
        } else {
            "这张图片无法解码，请换成 JPG / PNG / WebP".to_string()
        }
    })?;
    let rgba = img.to_rgba8();
    let mode = detect_import_mode(&rgba);

    let encode_edge = |edge: u32| -> Result<String, String> {
        let max_side = rgba.width().max(rgba.height()).max(1);
        let resized = if max_side > edge {
            let scale = edge as f32 / max_side as f32;
            let w = (rgba.width() as f32 * scale).round().max(1.0) as u32;
            let h = (rgba.height() as f32 * scale).round().max(1.0) as u32;
            DynamicImage::ImageRgba8(imageops::resize(&rgba, w, h, imageops::FilterType::CatmullRom))
        } else {
            DynamicImage::ImageRgba8(rgba.clone())
        };
        encode_image_data_url(&resized, 7_500_000)
    };
    let image_url = encode_edge(3840).or_else(|_| encode_edge(2560))?;

    // 360×240 缩略图，竖直偏上 30% 裁切
    let cover = (360.0 / rgba.width() as f32).max(240.0 / rgba.height() as f32);
    let sw = (rgba.width() as f32 * cover).round().max(360.0) as u32;
    let sh = (rgba.height() as f32 * cover).round().max(240.0) as u32;
    let scaled = imageops::resize(&rgba, sw, sh, imageops::FilterType::Triangle);
    let crop_x = ((sw as i32 - 360) / 2).max(0) as u32;
    let crop_y = (((sh as i32 - 240) as f32 * 0.3).round() as i32).max(0) as u32;
    let cropped = imageops::crop_imm(&scaled, crop_x, crop_y, 360, 240).to_image();
    let thumb_url = encode_image_data_url(&DynamicImage::ImageRgba8(cropped), 280_000)?;

    Ok((image_url, thumb_url, mode))
}

/// 按视口宽度返回主题网格列数（>1120 5 列，≤1120 4 列，G-069）和 3:2 缩略图高度。
pub fn grid_columns_and_thumb_height(viewport_w: f32, modal_w: f32) -> (usize, f32) {
    let cols: usize = if viewport_w <= 1120.0 { 4 } else { 5 };
    let inner_w = (modal_w - 44.0).max(240.0);
    let card_w = (inner_w - (cols.saturating_sub(1) as f32) * 10.0) / cols as f32;
    let thumb_w = (card_w - 12.0).max(60.0);
    (cols, (thumb_w * 2.0 / 3.0).round())
}

pub fn slider_value_from_bounds(x_px: f32, bounds: Option<Bounds<Pixels>>, fallback: f32) -> f32 {
    bounds
        .map(|b| {
            let w = f32::from(b.size.width).max(1.0);
            (((x_px - f32::from(b.origin.x)) / w) * 100.0)
                .clamp(0.0, 100.0)
                .round()
        })
        .unwrap_or(fallback)
}

#[derive(Default)]
pub struct ThemePickerState {
    pub custom: Vec<Background>,
    pub loaded: bool,
    pub importing: bool,
    pub modal_open: bool,
    pub busy_ids: HashSet<String>,
    pub builtin_thumbs: HashMap<&'static str, ImageSource>,
    pub custom_thumbs: HashMap<String, ImageSource>,
    pub veil_track_bounds: Option<Bounds<Pixels>>,
    pub focus_track_bounds: Option<Bounds<Pixels>>,
    pub veil_focus: Option<FocusHandle>,
    pub pos_focus: Option<FocusHandle>,
    pub card_focus: HashMap<String, FocusHandle>,
    pub modal_guard: ui::ModalBackdropGuard,
    pub viewport_width: Option<f32>,
    pub viewport_height: Option<f32>,
    pub dragging_veil: bool,
    pub dragging_focus: bool,
    pub last_light: f32,
    pub apply_seq: u64,
}

impl ThemePickerState {
    fn card_focus_handle(&mut self, key: &str, cx: &mut App) -> FocusHandle {
        self.card_focus
            .entry(key.to_string())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    fn builtin_thumb(&mut self, theme: &BuiltinTheme) -> Option<ImageSource> {
        if theme.plain || theme.thumb_bytes.is_empty() {
            return None;
        }
        if let Some(src) = self.builtin_thumbs.get(theme.id) {
            return Some(src.clone());
        }
        let src: ImageSource = Arc::new(Image::from_bytes(gpui_kit::ImageFormat::Webp, theme.thumb_bytes.to_vec())).into();
        self.builtin_thumbs.insert(theme.id, src.clone());
        Some(src)
    }

    fn custom_thumb(&mut self, item: &Background) -> Option<ImageSource> {
        if let Some(src) = self.custom_thumbs.get(&item.id) {
            return Some(src.clone());
        }
        let src = ui::data_image(&item.thumb)?;
        self.custom_thumbs.insert(item.id.clone(), src.clone());
        Some(src)
    }
}

impl Hub {
    fn sync_backdrop_style(&self) {
        let light = if self.theme_picker.last_light > 0.0 || self.picture.is_some() {
            self.theme_picker.last_light
        } else {
            1.0
        };
        backdrop::set_active_style(BackdropStyle {
            focus: self.theme_focus,
            pastel: self.theme_pastel,
            tinted: self.theme_tinted,
            light,
        });
    }

    pub fn load_custom_backgrounds(&mut self, cx: &mut Context<Self>) {
        let task = invoke::<Vec<Background>>(cx, "list_backgrounds", json!({}));
        cx.spawn(async move |this, cx| {
            if let Ok(list) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.theme_picker.custom_thumbs.retain(|id, _| list.iter().any(|b| &b.id == id));
                    this.theme_picker.custom = list;
                    this.theme_picker.loaded = true;
                    cx.notify();
                });
            } else {
                let _ = this.update(cx, |this, cx| {
                    this.theme_picker.loaded = true;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 应用主题并实时写入 prefs，同步刷新 Hub 背景与强调色（G-024 / G-026 / G-055 / G-056）。
    pub fn apply_theme_choice(&mut self, choice: ThemeChoice, persist: bool, cx: &mut Context<Self>) {
        let choice = ThemeChoice {
            id: choice.id,
            veil: choice.veil.clamp(0.0, 100.0),
        };
        if persist {
            save_choice(&choice);
        }
        let id_changed = self.theme_id != choice.id;
        self.theme_id = choice.id.clone();
        self.theme_veil = choice.veil;
        self.veil = backdrop::veil_at(choice.veil);

        if !id_changed && (choice.id == "plain" || !choice.id.starts_with("custom:") || self.picture.is_some()) {
            // 仅调浓淡：保留旧缓存图，走 80ms 异步防抖重合成，绝不主线程卡顿（G-056）。
            self.sync_backdrop_style();
            self.request_backdrop_refresh(cx);
            cx.notify();
            return;
        }

        self.theme_picker.apply_seq = self.theme_picker.apply_seq.wrapping_add(1);
        let seq = self.theme_picker.apply_seq;
        let id = choice.id;
        let custom = id.strip_prefix("custom:").map(str::to_string);

        if id == "plain" {
            let (base, _) = button_colors(DEFAULT_HUE);
            self.set_target_btn(base, Instant::now());
            self.picture = None;
            self.mode = Mode::Cover;
            self.theme_focus = 30.0;
            self.theme_pastel = false;
            self.theme_tinted = false;
            self.theme_picker.last_light = 1.0;
            self.sync_backdrop_style();
            self.request_backdrop_refresh(cx);
            cx.notify();
            return;
        }

        let (image_task, list_task) = match &custom {
            Some(cid) => (
                Some(invoke::<String>(cx, "background_image", json!({ "id": cid }))),
                Some(invoke::<Vec<Background>>(cx, "list_backgrounds", json!({}))),
            ),
            None => (None, None),
        };

        cx.spawn(async move |this, cx| {
            let mut picture = None;
            let mut mode = Mode::Cover;
            let mut focus = 30.0f32;
            let mut pastel = false;
            let mut custom_list = None;
            if let (Some(img_t), Some(list_t)) = (image_task, list_task) {
                if let (Ok(url), Ok(list)) = (img_t.await, list_t.await) {
                    picture = url
                        .split_once(',')
                        .and_then(|(_, b)| base64::engine::general_purpose::STANDARD.decode(b).ok())
                        .and_then(|b| image::load_from_memory(&b).ok())
                        .map(|i| i.to_rgba8());
                    if let Some(bg) = list.iter().find(|b| Some(&b.id) == custom.as_ref()) {
                        if bg.mode == "figure" {
                            mode = Mode::Figure;
                        }
                        if let Some(f) = bg.focus {
                            focus = (f as f32).clamp(0.0, 100.0);
                        }
                    }
                    custom_list = Some(list);
                }
            }
            if picture.is_none() {
                let builtin_id = if custom.is_some() { "chenwu" } else { id.as_str() };
                pastel = builtin_id != "plain";
                picture = builtin_picture(builtin_id);
            }
            let _ = this.update(cx, |this, cx| {
                if this.theme_picker.apply_seq != seq {
                    return;
                }
                if let Some(list) = custom_list {
                    this.theme_picker.custom = list;
                    this.theme_picker.loaded = true;
                }
                let look = picture.as_ref().map(backdrop::inspect);
                let hue = look.map(|l| l.hue).unwrap_or(DEFAULT_HUE);
                let light = look.map(|l| l.light).unwrap_or(1.0);
                let tinted = mode == Mode::Figure && look.is_some_and(|l| !l.white_edges);
                let (base, _) = button_colors(hue);
                this.set_target_btn(base, Instant::now());
                this.theme_focus = focus;
                this.theme_pastel = pastel;
                this.theme_tinted = tinted;
                this.theme_picker.last_light = light;
                this.picture = picture;
                this.mode = mode;
                this.sync_backdrop_style();
                this.request_backdrop_refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn import_background_files(&mut self, cx: &mut Context<Self>) {
        if self.theme_picker.importing {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("导入主题背景图片（支持 JPG / PNG / WebP）".into()),
        });
        self.theme_picker.importing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let paths = rx.await.ok().and_then(|r| r.ok()).flatten().unwrap_or_default();
            if paths.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.theme_picker.importing = false;
                    cx.notify();
                });
                return;
            }
            let total = paths.len();
            let mut ok_count = 0usize;
            let mut last_id = String::new();
            let mut still_gif = 0usize;
            for path in paths {
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("我的图片").to_string();
                let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or("我的图片").to_string();
                if fname.to_lowercase().ends_with(".gif") {
                    still_gif += 1;
                }
                let prepared = cx
                    .background_executor()
                    .spawn(async move { prepare_import_image(&path) })
                    .await;
                match prepared {
                    Ok((image_url, thumb_url, mode)) => {
                        let Ok(task) = this.update(cx, |_, cx| {
                            invoke::<String>(
                                cx,
                                "add_background",
                                json!({ "name": stem, "mode": mode, "image": image_url, "thumb": thumb_url }),
                            )
                        }) else {
                            break;
                        };
                        match task.await {
                            Ok(id) => {
                                last_id = id;
                                ok_count += 1;
                            }
                            Err(err) => {
                                let _ = this.update(cx, |this, cx| this.toast(format!("{fname}：{err}"), true, cx));
                            }
                        }
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| this.toast(format!("{fname}：{err}"), true, cx));
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.theme_picker.importing = false;
                this.load_custom_backgrounds(cx);
                if !last_id.is_empty() {
                    let choice = ThemeChoice {
                        id: format!("custom:{last_id}"),
                        veil: this.theme_veil,
                    };
                    this.apply_theme_choice(choice, true, cx);
                    if ok_count == total {
                        let extra = if still_gif > 0 { "（动图只保留第一帧）" } else { "" };
                        this.toast(format!("已导入 {ok_count} 张图片{extra}"), false, cx);
                    }
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_background_mode(&mut self, raw_id: String, next_mode: &'static str, cx: &mut Context<Self>) {
        if self.theme_picker.busy_ids.contains(&raw_id) {
            return;
        }
        self.theme_picker.busy_ids.insert(raw_id.clone());
        cx.notify();
        let task = invoke::<()>(cx, "set_background_mode", json!({ "id": raw_id, "mode": next_mode }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.theme_picker.busy_ids.remove(&raw_id);
                match res {
                    Ok(()) => {
                        if let Some(bg) = this.theme_picker.custom.iter_mut().find(|b| b.id == raw_id) {
                            bg.mode = next_mode.into();
                        }
                        if this.theme_id == format!("custom:{raw_id}") {
                            this.mode = if next_mode == "figure" { Mode::Figure } else { Mode::Cover };
                            this.theme_tinted = this.mode == Mode::Figure
                                && this.picture.as_ref().is_some_and(|p| !has_white_edges(p));
                            this.sync_backdrop_style();
                            this.request_backdrop_refresh(cx);
                        }
                        this.load_custom_backgrounds(cx);
                        cx.notify();
                    }
                    Err(err) => this.toast(err, true, cx),
                }
            });
        })
        .detach();
    }

    fn remove_custom_background(&mut self, raw_id: String, cx: &mut Context<Self>) {
        if self.theme_picker.busy_ids.contains(&raw_id) {
            return;
        }
        self.theme_picker.busy_ids.insert(raw_id.clone());
        cx.notify();
        let task = invoke::<()>(cx, "remove_background", json!({ "id": raw_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.theme_picker.busy_ids.remove(&raw_id);
                match res {
                    Ok(()) => {
                        this.theme_picker.custom.retain(|b| b.id != raw_id);
                        this.theme_picker.custom_thumbs.remove(&raw_id);
                        if this.theme_id == format!("custom:{raw_id}") {
                            this.apply_theme_choice(
                                ThemeChoice { id: "chenwu".into(), veil: this.theme_veil },
                                true,
                                cx,
                            );
                        } else {
                            cx.notify();
                        }
                    }
                    Err(err) => this.toast(err, true, cx),
                }
            });
        })
        .detach();
    }

    fn save_background_focus(&mut self, raw_id: String, focus: f64, cx: &mut Context<Self>) {
        let task = invoke::<()>(cx, "set_background_focus", json!({ "id": raw_id, "focus": focus }));
        cx.spawn(async move |this, cx| {
            if let Err(err) = task.await {
                let _ = this.update(cx, |this, cx| this.toast(err, true, cx));
            }
        })
        .detach();
    }

    fn update_dragged_slider(&mut self, x_px: f32, persist_veil: bool, cx: &mut Context<Self>) {
        if self.theme_picker.dragging_veil {
            let val = slider_value_from_bounds(x_px, self.theme_picker.veil_track_bounds, self.theme_veil);
            let id_cur = self.theme_id.clone();
            self.apply_theme_choice(ThemeChoice { id: id_cur, veil: val }, persist_veil, cx);
        } else if self.theme_picker.dragging_focus {
            let val = slider_value_from_bounds(x_px, self.theme_picker.focus_track_bounds, self.theme_focus);
            if let Some(cid) = self.theme_id.strip_prefix("custom:").map(str::to_string) {
                if let Some(bg) = self.theme_picker.custom.iter_mut().find(|b| b.id == cid) {
                    bg.focus = Some(val as f64);
                }
                self.theme_focus = val;
                self.sync_backdrop_style();
                self.request_backdrop_refresh(cx);
                cx.notify();
            }
        }
    }

    fn finish_slider_drag(&mut self, cx: &mut Context<Self>) {
        if self.theme_picker.dragging_veil {
            self.theme_picker.dragging_veil = false;
            let choice = ThemeChoice { id: self.theme_id.clone(), veil: self.theme_veil };
            save_choice(&choice);
            cx.notify();
        }
        if self.theme_picker.dragging_focus {
            self.theme_picker.dragging_focus = false;
            if let Some(cid) = self.theme_id.strip_prefix("custom:").map(str::to_string) {
                if let Some(focus) = self.theme_picker.custom.iter().find(|b| b.id == cid).and_then(|b| b.focus) {
                    self.save_background_focus(cid, focus, cx);
                }
            }
            cx.notify();
        }
    }

    fn step_slider(&mut self, is_veil: bool, delta: f32, cx: &mut Context<Self>) {
        if is_veil {
            let next = (self.theme_veil + delta).clamp(0.0, 100.0).round();
            let id_cur = self.theme_id.clone();
            self.apply_theme_choice(ThemeChoice { id: id_cur, veil: next }, true, cx);
        } else if let Some(cid) = self.theme_id.strip_prefix("custom:").map(str::to_string) {
            let cur = self
                .theme_picker
                .custom
                .iter()
                .find(|b| b.id == cid)
                .and_then(|b| b.focus)
                .unwrap_or(self.theme_focus as f64) as f32;
            let next = (cur + delta).clamp(0.0, 100.0).round();
            if let Some(bg) = self.theme_picker.custom.iter_mut().find(|b| b.id == cid) {
                bg.focus = Some(next as f64);
            }
            self.theme_focus = next;
            self.sync_backdrop_style();
            self.request_backdrop_refresh(cx);
            self.save_background_focus(cid, next as f64, cx);
            cx.notify();
        }
    }

    fn slider_bar(
        &mut self,
        id: &'static str,
        value: f32,
        is_veil: bool,
        tip: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pct = (value / 100.0).clamp(0.0, 1.0);
        let btn = self.btn;
        let fill_color = crate::inquiries::mix_btn_white(btn, 0.55, 1.0);
        let thumb_border = crate::inquiries::mix_btn_white(btn, 0.70, 1.0);
        let focus_handle = if is_veil {
            self.theme_picker
                .veil_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone()
        } else {
            self.theme_picker
                .pos_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone()
        };

        div()
            .id(id)
            .track_focus(&focus_handle)
            .relative()
            .flex_1()
            .h(px(22.))
            .flex()
            .items_center()
            .cursor_pointer()
            .tooltip(ui::hover_tip(tip))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let step = if ev.keystroke.modifiers.shift { 10.0 } else { 2.0 };
                match ev.keystroke.key.as_str() {
                    "left" => {
                        this.step_slider(is_veil, -step, cx);
                        cx.stop_propagation();
                    }
                    "right" => {
                        this.step_slider(is_veil, step, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.theme_picker.modal_guard.clear();
                    if is_veil {
                        this.theme_picker.dragging_veil = true;
                        this.theme_picker.dragging_focus = false;
                    } else {
                        this.theme_picker.dragging_focus = true;
                        this.theme_picker.dragging_veil = false;
                    }
                    this.update_dragged_slider(f32::from(ev.position.x), is_veil, cx);
                }),
            )
            .child(
                div()
                    .w_full()
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(rgba(0x767eac24))
                    .relative()
                    .child(div().h_full().w(relative(pct)).rounded(px(1.)).bg(fill_color))
                    .child(
                        div()
                            .absolute()
                            .left(relative(pct))
                            .top(px(-5.))
                            .ml(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(white())
                            .border(px(1.5))
                            .border_color(thumb_border)
                            .shadow(vec![BoxShadow {
                                color: rgba(0x50568c2e).into(),
                                offset: point(px(0.), px(1.)),
                                blur_radius: crate::ui::css_blur(4.),
                                spread_radius: px(0.),
                                inset: false,
                            }]),
                    ),
            )
            .child({
                let view = cx.entity().clone();
                canvas(
                    move |bounds, _, cx| {
                        let _ = view.update(cx, |this, _| {
                            if is_veil {
                                this.theme_picker.veil_track_bounds = Some(bounds);
                            } else {
                                this.theme_picker.focus_track_bounds = Some(bounds);
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            })
            .into_any_element()
    }

    pub fn theme_picker_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if !self.theme_picker.loaded {
            self.load_custom_backgrounds(cx);
        }

        let viewport_w = self.theme_picker.viewport_width.unwrap_or(1260.0);
        let (cols, thumb_h) = grid_columns_and_thumb_height(viewport_w, 660.0);
        let current_id = self.theme_id.clone();
        let current_veil = self.theme_veil;
        let btn = self.btn;

        let mut cards: Vec<AnyElement> = Vec::new();
        for theme in BUILTIN_THEMES.iter() {
            let selected = current_id == theme.id;
            let thumb = self.theme_picker.builtin_thumb(theme);
            let tid = theme.id.to_string();
            let tid_key = tid.clone();
            let fh = self
                .theme_picker
                .card_focus_handle(&format!("builtin:{}", theme.id), cx);
            let thumb_el = if theme.plain {
                // 素净卡片双径向柔和渐变底色（theme.css `.theme-thumb.plain`，R2-4）
                static PLAIN_THUMB: std::sync::OnceLock<Arc<RenderImage>> = std::sync::OnceLock::new();
                let src: ImageSource = Arc::clone(
                    PLAIN_THUMB.get_or_init(|| ui::render_image(backdrop::plain_thumb_image(180, 120))),
                )
                .into();
                div()
                    .w_full()
                    .h(px(thumb_h))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgba(0xdcd2f699))
                    .child(img(src).size_full().object_fit(ObjectFit::Fill))
                    .into_any_element()
            } else if let Some(src) = thumb {
                div()
                    .w_full()
                    .h(px(thumb_h))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(img(src).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover))
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .h(px(thumb_h))
                    .rounded(px(8.))
                    .bg(rgba(0xffffff80))
                    .into_any_element()
            };

            cards.push(
                div()
                    .id(SharedString::from(format!("theme-builtin-{}", theme.id)))
                    .track_focus(&fh)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(6.))
                    .rounded(px(12.))
                    .border(px(1.5))
                    .border_color(if selected { btn } else { transparent_black() })
                    .bg(if selected {
                        rgba(0xffffffeb)
                    } else {
                        rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .when(!selected, |d| d.hover(|d| d.bg(rgba(0xffffff80))))
                    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                        let k = ev.keystroke.key.as_str();
                        if k.eq_ignore_ascii_case("enter") || k == "space" || k == " " {
                            let veil = this.theme_veil;
                            this.apply_theme_choice(ThemeChoice { id: tid_key.clone(), veil }, true, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let veil = this.theme_veil;
                        this.apply_theme_choice(ThemeChoice { id: tid.clone(), veil }, true, cx);
                    }))
                    .child(thumb_el)
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(4.))
                            .px(px(3.))
                            .pb(px(2.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0x4b5373))
                                    .truncate()
                                    .child(theme.name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(0x959bb6))
                                    .child(if theme.plain { "纯色" } else { "内置" }),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let custom_list = self.theme_picker.custom.clone();
        for item in custom_list {
            let full_id = format!("custom:{}", item.id);
            let full_id_key = full_id.clone();
            let selected = current_id == full_id;
            let raw_id = item.id.clone();
            let raw_id_mode = item.id.clone();
            let raw_id_del = item.id.clone();
            let next_mode = if item.mode == "figure" { "cover" } else { "figure" };
            let mode_label = if item.mode == "figure" { "立绘" } else { "铺满" };
            let thumb = self.theme_picker.custom_thumb(&item);
            let fh = self
                .theme_picker
                .card_focus_handle(&format!("custom:{raw_id}"), cx);

            let thumb_el = if let Some(src) = thumb {
                div()
                    .w_full()
                    .h(px(thumb_h))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(img(src).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover))
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .h(px(thumb_h))
                    .rounded(px(8.))
                    .bg(rgba(0xeeebf9cc))
                    .into_any_element()
            };

            cards.push(
                div()
                    .id(SharedString::from(format!("theme-custom-{raw_id}")))
                    .track_focus(&fh)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(6.))
                    .rounded(px(12.))
                    .border(px(1.5))
                    .border_color(if selected { btn } else { transparent_black() })
                    .bg(if selected {
                        rgba(0xffffffeb)
                    } else {
                        rgba(0x00000000)
                    })
                    .cursor_pointer()
                    .when(!selected, |d| d.hover(|d| d.bg(rgba(0xffffff80))))
                    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                        let k = ev.keystroke.key.as_str();
                        if k.eq_ignore_ascii_case("enter") || k == "space" || k == " " {
                            let veil = this.theme_veil;
                            this.apply_theme_choice(ThemeChoice { id: full_id_key.clone(), veil }, true, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let veil = this.theme_veil;
                        this.apply_theme_choice(ThemeChoice { id: full_id.clone(), veil }, true, cx);
                    }))
                    .child(thumb_el)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(2.))
                            .px(px(2.))
                            .pb(px(2.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(rgb(0x4b5373))
                                    .child(item.name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(0.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("theme-mode-{raw_id_mode}")))
                                            .px(px(4.))
                                            .py(px(1.))
                                            .rounded(px(6.))
                                            .text_size(px(10.5))
                                            .text_color(rgb(0x6c62a8))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(rgba(0xffffffcc)))
                                            .tooltip(ui::hover_tip("切换显示方式（立绘 / 铺满）"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.toggle_background_mode(
                                                    raw_id_mode.clone(),
                                                    next_mode,
                                                    cx,
                                                );
                                            }))
                                            .child(mode_label),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("theme-rm-{raw_id_del}")))
                                            .px(px(4.))
                                            .py(px(1.))
                                            .rounded(px(6.))
                                            .text_size(px(10.5))
                                            .text_color(rgb(0xad6659))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(rgba(0xfff3f0ff)))
                                            .tooltip(ui::hover_tip("删除这张背景"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.remove_custom_background(raw_id_del.clone(), cx);
                                            }))
                                            .child("×"),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // 导入图片卡片（虚线边框，G-069）
        let importing = self.theme_picker.importing;
        let import_fh = self.theme_picker.card_focus_handle("import", cx);
        cards.push(
            div()
                .id("theme-import-btn")
                .track_focus(&import_fh)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(6.))
                .rounded(px(12.))
                .when(!importing, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffff80))))
                .when(importing, |d| d.opacity(0.6))
                .tooltip(ui::hover_tip("导入你自己的图片（可多选），只保存在这台设备上"))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    let k = ev.keystroke.key.as_str();
                    if k.eq_ignore_ascii_case("enter") || k == "space" || k == " " {
                        this.import_background_files(cx);
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(|this, _, _, cx| this.import_background_files(cx)))
                .child(
                    div()
                        .w_full()
                        .h(px(thumb_h))
                        .rounded(px(8.))
                        .bg(rgba(0xffffff99))
                        .border_1()
                        .border_dashed()
                        .border_color(rgba(0xa598d8b0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(24.))
                        .text_color(rgb(0x8a80c0))
                        .child("＋"),
                )
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .px(px(3.))
                        .pb(px(2.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(0x4b5373))
                                .child(if importing { "导入中…" } else { "导入图片" }),
                        )
                        .child(div().text_size(px(11.)).text_color(rgb(0x959bb6)).child("可多选")),
                )
                .into_any_element(),
        );

        let custom_cover = self
            .theme_id
            .strip_prefix("custom:")
            .and_then(|cid| self.theme_picker.custom.iter().find(|b| b.id == cid))
            .filter(|b| b.mode == "cover")
            .map(|b| b.focus.unwrap_or(30.0) as f32);

        let veil_slider = self.slider_bar(
            "veil-slider",
            current_veil,
            true,
            "拖动或按方向键调节背景浓淡",
            cx,
        );
        let veil_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .mt(px(18.))
            .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("背景浓淡"))
            .child(
                div()
                    .flex_1()
                    .max_w(px(340.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("淡雅"))
                    .child(veil_slider)
                    .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("清晰")),
            );

        let focus_row = custom_cover.map(|focus_val| {
            let pos_slider = self.slider_bar(
                "focus-slider",
                focus_val,
                false,
                "拖动或按方向键调整横图竖直裁剪位置",
                cx,
            );
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .mt(px(10.))
                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("画面位置"))
                .child(
                    div()
                        .flex_1()
                        .max_w(px(340.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("偏上"))
                        .child(pos_slider)
                        .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("偏下")),
                )
        });

        let accent_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .mt(px(20.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0x7f86a3))
                    .child("内置背景不含任何人物，适合所有人"),
            )
            .child(
                primary_button("theme-done-btn", btn, "完成", false)
                    .h(px(34.))
                    .rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.theme_picker.modal_open = false;
                        this.motion.close_overlay("theme-modal");
                        cx.notify();
                    })),
            );

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut iter = cards.into_iter();
        loop {
            let chunk: Vec<AnyElement> = iter.by_ref().take(cols).collect();
            if chunk.is_empty() {
                break;
            }
            let missing = cols.saturating_sub(chunk.len());
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .gap(px(10.))
                    .children(chunk)
                    .children((0..missing).map(|_| div().flex_1().min_w_0().into_any_element()))
                    .into_any_element(),
            );
        }

        let vh = self.theme_picker.viewport_height.unwrap_or(720.0);
        let ratio = if focus_row.is_some() { 0.46 } else { 0.52 };
        let grid_max_h = (vh * ratio).clamp(220.0, 468.0);
        let inner = div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .id("theme-grid-scroll")
                    .max_h(px(grid_max_h))
                    .overflow_y_scroll()
                    .pr(px(10.))
                    .child(div().flex().flex_col().gap(px(10.)).children(rows)),
            )
            .child(veil_row)
            .children(focus_row)
            .child(accent_row);
        self.motion.apply_modal_in("theme-modal", inner).into_any_element()
    }

    pub fn render_theme_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.theme_picker.modal_open {
            return None;
        }
        self.motion.open_overlay("theme-modal", crate::motion::OverlayKind::Modal);
        let frame = self.motion.overlay_frame("theme-modal");
        let guard = self.theme_picker.modal_guard.clone();
        let body = self.theme_picker_body(cx);
        let view_for_measure = cx.entity().clone();
        let shell = ui::modal_shell(
            "theme-modal",
            660.0,
            "主题背景",
            "点一下立即生效。导入的图片只保存在这台设备上，竖图默认当立绘、横图铺满，可以在卡片上切换。",
            frame.backdrop_alpha,
            guard,
            body,
            cx.listener(|this, _, _, cx| {
                this.theme_picker.modal_open = false;
                this.finish_slider_drag(cx);
                this.motion.close_overlay("theme-modal");
                cx.notify();
            }),
        )
        // 拖动事件挂在全屏遮罩层，鼠标移出 22px 轨道仍可持续拖动且松手必定复位（G-056）。
        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
            if !this.theme_picker.dragging_veil && !this.theme_picker.dragging_focus {
                return;
            }
            if !ev.dragging() {
                this.finish_slider_drag(cx);
                return;
            }
            this.update_dragged_slider(f32::from(ev.position.x), false, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.finish_slider_drag(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.finish_slider_drag(cx)),
        )
        .child({
            canvas(
                move |bounds, _, cx| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let _ = view_for_measure.update(cx, |this, _| {
                        if this.theme_picker.viewport_width != Some(w) {
                            this.theme_picker.viewport_width = Some(w);
                        }
                        if this.theme_picker.viewport_height != Some(h) {
                            this.theme_picker.viewport_height = Some(h);
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        });
        Some(shell.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    use super::{button_colors, detect_import_mode, has_white_edges, parse_saved_choice, veil_label, ThemeChoice};

    #[test]
    fn saved_theme_parses_numeric_and_legacy_veil_stops() {
        assert_eq!(parse_saved_choice(None), ThemeChoice { id: "chenwu".into(), veil: 50.0 });
        assert_eq!(
            parse_saved_choice(Some(r#"{"id":"bohe","veil":82}"#)),
            ThemeChoice { id: "bohe".into(), veil: 82.0 }
        );
        assert_eq!(
            parse_saved_choice(Some(r#"{"id":"plain","veil":"soft"}"#)),
            ThemeChoice { id: "plain".into(), veil: 0.0 }
        );
        assert_eq!(
            parse_saved_choice(Some(r#"{"id":"muzi","veil":"clear"}"#)),
            ThemeChoice { id: "muzi".into(), veil: 100.0 }
        );
        assert_eq!(
            parse_saved_choice(Some(r#"{"id":"haiyan","veil":200}"#)),
            ThemeChoice { id: "haiyan".into(), veil: 100.0 }
        );
    }

    #[test]
    fn white_edges_and_import_mode_match_ts_logic() {
        let white_portrait = RgbaImage::from_pixel(100, 160, image::Rgba([255, 255, 255, 255]));
        assert!(has_white_edges(&white_portrait));
        assert_eq!(detect_import_mode(&white_portrait), "figure");

        let dark_portrait = RgbaImage::from_pixel(100, 160, image::Rgba([40, 50, 70, 255]));
        assert!(!has_white_edges(&dark_portrait));
        assert_eq!(detect_import_mode(&dark_portrait), "cover");

        let landscape = RgbaImage::from_pixel(160, 100, image::Rgba([255, 255, 255, 255]));
        assert_eq!(detect_import_mode(&landscape), "cover");
    }

    #[test]
    fn button_colors_match_accent_ts() {
        let (base, hover) = button_colors(248.0);
        assert!((base.h - 248.0 / 360.0).abs() < 1e-4);
        assert!((base.s - 0.34).abs() < 1e-4);
        assert!((base.l - 0.64).abs() < 1e-4);
        assert!((hover.l - 0.58).abs() < 1e-4);
        assert_eq!(veil_label(10.0), "淡雅");
        assert_eq!(veil_label(50.0), "适中");
        assert_eq!(veil_label(90.0), "清晰");
    }

    #[test]
    fn responsive_grid_and_slider_clamping_match_ts() {
        use super::{grid_columns_and_thumb_height, slider_value_from_bounds};
        use gpui_kit::{point, px, size, Bounds};

        let (cols_wide, h_wide) = grid_columns_and_thumb_height(1260.0, 660.0);
        assert_eq!(cols_wide, 5);
        assert!((h_wide - 69.0).abs() <= 2.0);

        let (cols_narrow, h_narrow) = grid_columns_and_thumb_height(1020.0, 660.0);
        assert_eq!(cols_narrow, 4);
        assert!(h_narrow > h_wide);

        let b = Bounds { origin: point(px(100.), px(20.)), size: size(px(200.), px(22.)) };
        assert_eq!(slider_value_from_bounds(100.0, Some(b), 50.0), 0.0);
        assert_eq!(slider_value_from_bounds(200.0, Some(b), 50.0), 50.0);
        assert_eq!(slider_value_from_bounds(450.0, Some(b), 50.0), 100.0);
    }
}
