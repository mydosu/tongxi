//! 主题与背景：src/theme_picker.ts + src/accent.ts 的 GPUI 迁移。
//! 内置柔光背景（5 张柔光 + 素净纯色）、自定义背景（list_backgrounds / add_background / remove_background /
//! set_background_mode / set_background_focus）、浓淡滑条（0~100）、画面位置滑条（0~100）、强调色计算，
//! 切换主题时实时写入 prefs（hub.theme）并刷新 Hub 窗口背景（backdrop.rs）。

use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    path::PathBuf,
    sync::Arc,
};

use base64::Engine;
use gpui_kit::{prelude::FluentBuilder as _, *};
use image::{imageops, DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    backdrop::{self, Mode},
    prefs,
    transport::invoke,
    types::Background,
    ui::{self, primary_button, text_button, INK, LINE},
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
    parse_saved_choice(prefs::get(THEME_PREF_KEY).as_deref())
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
    pub dragging_veil: bool,
    pub dragging_focus: bool,
    pub apply_seq: u64,
}

impl ThemePickerState {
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

    /// 应用主题并实时写入 prefs，同步刷新 Hub 背景与强调色（main.rs load_theme + theme_picker.ts applyTheme）。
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
        self.backdrop = None;

        if !id_changed && (choice.id == "plain" || !choice.id.starts_with("custom:") || self.picture.is_some()) {
            cx.notify();
            return;
        }

        self.theme_picker.apply_seq = self.theme_picker.apply_seq.wrapping_add(1);
        let seq = self.theme_picker.apply_seq;
        let id = choice.id;
        let custom = id.strip_prefix("custom:").map(str::to_string);

        if id == "plain" {
            let (base, _) = button_colors(DEFAULT_HUE);
            self.btn = base;
            let b = Rgba::from(base);
            let mix = |c: f32| (c * 0.2 + 0.55 * 0.8) / 0.64;
            self.btn_soft = Rgba { r: mix(b.r), g: mix(b.g), b: mix(b.b), a: 0.64 }.into();
            self.picture = None;
            self.mode = Mode::Cover;
            self.backdrop = None;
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
            let mut custom_list = None;
            if let (Some(img_t), Some(list_t)) = (image_task, list_task) {
                if let (Ok(url), Ok(list)) = (img_t.await, list_t.await) {
                    picture = url
                        .split_once(',')
                        .and_then(|(_, b)| base64::engine::general_purpose::STANDARD.decode(b).ok())
                        .and_then(|b| image::load_from_memory(&b).ok())
                        .map(|i| i.to_rgba8());
                    if list.iter().any(|b| Some(&b.id) == custom.as_ref() && b.mode == "figure") {
                        mode = Mode::Figure;
                    }
                    custom_list = Some(list);
                }
            }
            if picture.is_none() {
                let builtin_id = if custom.is_some() { "chenwu" } else { id.as_str() };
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
                let hue = picture.as_ref().map(backdrop::hue).unwrap_or(DEFAULT_HUE);
                let (base, _) = button_colors(hue);
                this.btn = base;
                let b = Rgba::from(base);
                let mix = |c: f32| (c * 0.2 + 0.55 * 0.8) / 0.64;
                this.btn_soft = Rgba { r: mix(b.r), g: mix(b.g), b: mix(b.b), a: 0.64 }.into();
                this.picture = picture;
                this.mode = mode;
                this.backdrop = None;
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
                            this.backdrop = None;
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

    fn slider_bar(
        &self,
        id: &'static str,
        value: f32,
        is_veil: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pct = (value / 100.0).clamp(0.0, 1.0);
        let btn = self.btn;
        let fill_color = crate::inquiries::mix_btn_white(btn, 0.55, 1.0);
        let thumb_border = crate::inquiries::mix_btn_white(btn, 0.70, 1.0);

        div()
            .id(id)
            .relative()
            .flex_1()
            .h(px(22.))
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    let bounds = if is_veil {
                        this.theme_picker.veil_track_bounds
                    } else {
                        this.theme_picker.focus_track_bounds
                    };
                    let val = bounds
                        .map(|b| {
                            let w = f32::from(b.size.width).max(1.0);
                            (((f32::from(ev.position.x) - f32::from(b.origin.x)) / w) * 100.0)
                                .clamp(0.0, 100.0)
                                .round()
                        })
                        .unwrap_or(value);
                    if is_veil {
                        this.theme_picker.dragging_veil = true;
                        let id_cur = this.theme_id.clone();
                        this.apply_theme_choice(ThemeChoice { id: id_cur, veil: val }, true, cx);
                    } else {
                        this.theme_picker.dragging_focus = true;
                        let cur_id = this.theme_id.strip_prefix("custom:").map(str::to_string);
                        if let Some(cid) = cur_id {
                            if let Some(bg) = this.theme_picker.custom.iter_mut().find(|b| b.id == cid) {
                                bg.focus = Some(val as f64);
                            }
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let dragging = if is_veil {
                    this.theme_picker.dragging_veil
                } else {
                    this.theme_picker.dragging_focus
                };
                if !dragging {
                    return;
                }
                if !ev.dragging() {
                    if is_veil {
                        this.theme_picker.dragging_veil = false;
                    } else {
                        this.theme_picker.dragging_focus = false;
                        if let Some(cid) = this.theme_id.strip_prefix("custom:").map(str::to_string) {
                            if let Some(focus) = this.theme_picker.custom.iter().find(|b| b.id == cid).and_then(|b| b.focus) {
                                this.save_background_focus(cid, focus, cx);
                            }
                        }
                    }
                    return;
                }
                let bounds = if is_veil {
                    this.theme_picker.veil_track_bounds
                } else {
                    this.theme_picker.focus_track_bounds
                };
                if let Some(b) = bounds {
                    let w = f32::from(b.size.width).max(1.0);
                    let val = (((f32::from(ev.position.x) - f32::from(b.origin.x)) / w) * 100.0)
                        .clamp(0.0, 100.0)
                        .round();
                    if is_veil {
                        let id_cur = this.theme_id.clone();
                        this.apply_theme_choice(ThemeChoice { id: id_cur, veil: val }, false, cx);
                    } else if let Some(cid) = this.theme_id.strip_prefix("custom:").map(str::to_string) {
                        if let Some(bg) = this.theme_picker.custom.iter_mut().find(|b| b.id == cid) {
                            bg.focus = Some(val as f64);
                        }
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if is_veil {
                        if this.theme_picker.dragging_veil {
                            this.theme_picker.dragging_veil = false;
                            let choice = ThemeChoice { id: this.theme_id.clone(), veil: this.theme_veil };
                            save_choice(&choice);
                        }
                    } else if this.theme_picker.dragging_focus {
                        this.theme_picker.dragging_focus = false;
                        if let Some(cid) = this.theme_id.strip_prefix("custom:").map(str::to_string) {
                            if let Some(focus) = this.theme_picker.custom.iter().find(|b| b.id == cid).and_then(|b| b.focus) {
                                this.save_background_focus(cid, focus, cx);
                            }
                        }
                    }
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
                                blur_radius: px(4.),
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

    pub fn theme_picker_body(&mut self, in_modal: bool, cx: &mut Context<Self>) -> AnyElement {
        if !self.theme_picker.loaded {
            self.load_custom_backgrounds(cx);
        }

        let current_id = self.theme_id.clone();
        let current_veil = self.theme_veil;
        let btn = self.btn;

        let mut cards: Vec<AnyElement> = Vec::new();
        for theme in BUILTIN_THEMES.iter() {
            let selected = current_id == theme.id;
            let thumb = self.theme_picker.builtin_thumb(theme);
            let tid = theme.id.to_string();
            let thumb_el = if theme.plain {
                div()
                    .w_full()
                    .h(px(72.))
                    .rounded(px(8.))
                    .bg(rgba(0xf4f2fbff))
                    .border_1()
                    .border_color(rgba(0xdcd2f699))
                    .into_any_element()
            } else if let Some(src) = thumb {
                div()
                    .w_full()
                    .h(px(72.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(img(src).size_full().object_fit(ObjectFit::Cover))
                    .into_any_element()
            } else {
                div().w_full().h(px(72.)).rounded(px(8.)).bg(rgba(0xffffff80)).into_any_element()
            };

            cards.push(
                div()
                    .id(SharedString::from(format!("theme-builtin-{}", theme.id)))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(6.))
                    .rounded(px(12.))
                    .bg(if selected { btn.opacity(0.14) } else { rgba(0x00000000).into() })
                    .when(selected, |d| d.shadow(vec![ui::ring(btn, 1.5)]))
                    .cursor_pointer()
                    .hover(|d| d.bg(if selected { btn.opacity(0.18) } else { rgba(0xffffff80).into() }))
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
                            .child(div().text_size(px(12.)).text_color(rgb(0x4b5373)).truncate().child(theme.name))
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
            let selected = current_id == full_id;
            let raw_id = item.id.clone();
            let raw_id_mode = item.id.clone();
            let raw_id_del = item.id.clone();
            let next_mode = if item.mode == "figure" { "cover" } else { "figure" };
            let mode_label = if item.mode == "figure" { "立绘" } else { "铺满" };
            let thumb = self.theme_picker.custom_thumb(&item);

            let thumb_el = if let Some(src) = thumb {
                div()
                    .w_full()
                    .h(px(72.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(img(src).size_full().object_fit(ObjectFit::Cover))
                    .into_any_element()
            } else {
                div().w_full().h(px(72.)).rounded(px(8.)).bg(rgba(0xeeebf9cc)).into_any_element()
            };

            cards.push(
                div()
                    .id(SharedString::from(format!("theme-custom-{raw_id}")))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(6.))
                    .rounded(px(12.))
                    .bg(if selected { btn.opacity(0.14) } else { rgba(0x00000000).into() })
                    .when(selected, |d| d.shadow(vec![ui::ring(btn, 1.5)]))
                    .cursor_pointer()
                    .hover(|d| d.bg(if selected { btn.opacity(0.18) } else { rgba(0xffffff80).into() }))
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
                            .child(div().min_w_0().flex_1().truncate().text_size(px(12.)).text_color(rgb(0x4b5373)).child(item.name))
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
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.toggle_background_mode(raw_id_mode.clone(), next_mode, cx);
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

        // 导入图片卡片
        let importing = self.theme_picker.importing;
        cards.push(
            div()
                .id("theme-import-btn")
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(6.))
                .rounded(px(12.))
                .when(!importing, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffff80))))
                .when(importing, |d| d.opacity(0.6))
                .on_click(cx.listener(|this, _, _, cx| this.import_background_files(cx)))
                .child(
                    div()
                        .w_full()
                        .h(px(72.))
                        .rounded(px(8.))
                        .bg(rgba(0xffffff99))
                        .border_1()
                        .border_color(rgba(0xa598d899))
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
                        .child(div().text_size(px(12.)).text_color(rgb(0x4b5373)).child(if importing { "导入中…" } else { "导入图片" }))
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

        let veil_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .mt(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("背景浓淡"))
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgba(0xffffff99))
                            .text_size(px(11.))
                            .text_color(rgb(0x666d8c))
                            .child(format!("{} · {}%", veil_label(current_veil), current_veil.round() as i32)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .max_w(px(340.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("淡雅"))
                    .child(self.slider_bar("veil-slider", current_veil, true, cx))
                    .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("清晰")),
            );

        let focus_row = custom_cover.map(|focus_val| {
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
                        .child(self.slider_bar("focus-slider", focus_val, false, cx))
                        .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("偏下")),
                )
        });

        let accent_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .mt(px(14.))
            .pt(px(12.))
            .border_t_1()
            .border_color(rgba(LINE))
            .child(div().text_size(px(12.)).text_color(rgb(0x7f86a3)).child("内置背景不含任何人物，适合所有人"))
            .when(in_modal, |d| {
                d.child(
                    primary_button("theme-done-btn", btn, "完成", false)
                        .h(px(34.))
                        .rounded(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.theme_picker.modal_open = false;
                            cx.notify();
                        })),
                )
            })
            .when(!in_modal, |d| {
                d.child(
                    text_button("theme-open-modal-btn", "弹窗预览")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.theme_picker.modal_open = true;
                            cx.notify();
                        })),
                )
            });

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut iter = cards.into_iter();
        loop {
            let chunk: Vec<AnyElement> = iter.by_ref().take(5).collect();
            if chunk.is_empty() {
                break;
            }
            let missing = 5usize.saturating_sub(chunk.len());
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

        div()
            .flex()
            .flex_col()
            .child(div().flex().flex_col().gap(px(10.)).children(rows))
            .child(veil_row)
            .children(focus_row)
            .child(accent_row)
            .into_any_element()
    }

    pub fn render_theme_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.theme_picker.modal_open {
            return None;
        }
        let body = self.theme_picker_body(true, cx);
        Some(
            div()
                .id("theme-modal-backdrop")
                .absolute()
                .inset_0()
                .bg(rgba(0x403e6433))
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.theme_picker.modal_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("theme-modal-card")
                        .w_full()
                        .max_w(px(660.))
                        .max_h(px(640.))
                        .overflow_y_scroll()
                        .rounded(px(18.))
                        .bg(rgba(0xfbfbffeb))
                        .border_1()
                        .border_color(rgba(0xffffffeb))
                        .shadow(vec![BoxShadow {
                            color: rgba(0x464a8238).into(),
                            offset: point(px(0.), px(24.)),
                            blur_radius: px(80.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .p(px(26.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.))
                                        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("主题背景"))
                                        .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("点一下立即生效。导入的图片只保存在这台设备上，竖图默认当立绘、横图铺满，可以在卡片上切换。")),
                                )
                                .child(
                                    div()
                                        .id("theme-modal-close")
                                        .size(px(30.))
                                        .rounded(px(8.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(16.))
                                        .text_color(rgb(0x666d8c))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xffffffcc)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.theme_picker.modal_open = false;
                                            cx.notify();
                                        }))
                                        .child("×"),
                                ),
                        )
                        .child(body),
                )
                .into_any_element(),
        )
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
}
