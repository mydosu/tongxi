//! 附件暂存与剪贴板/文件选择：照 `src/attachments.ts` 的 `stage_attachment` / `paste_clipboard_files` / `composeMessage`
//! 补齐输入区「＋」选文件、输入框 `Ctrl+V` 粘贴图片/文件、待发附件胶囊展示与删除。

use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use gpui_kit::{
    component::input::TextareaState,
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;

use crate::{
    prefs, thumb,
    transport::{self, invoke},
    ui::{self, LINE},
    Hub, Thumbs,
};

pub const MAX_ATTACHMENTS: usize = 20;
pub const MAX_ATTACHMENT_BYTES: usize = 32 * 1024 * 1024;
const ATTACHMENTS_OPEN: &str = "```tongxi-attachments\n";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StagedAttachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub bytes: usize,
    pub path: String,
}

/// 照 `src/attachments.ts` `composeMessage`：有附件时附上 `tongxi-attachments` 代码块。
pub fn compose_message(attachments: &[StagedAttachment], text: &str) -> String {
    let trimmed = text.trim();
    if attachments.is_empty() {
        return trimmed.to_string();
    }
    let body = if trimmed.is_empty() {
        "请查看附件。"
    } else {
        trimmed
    };
    let json = serde_json::to_string(attachments).unwrap_or_else(|_| "[]".to_string());
    format!("{body}\n\n{ATTACHMENTS_OPEN}{json}\n```")
}

/// 照 `src/attachments.ts` `mountAnswerFiles`：把附件本地路径拼成回答文本。
pub fn format_answer_lines(items: &[StagedAttachment]) -> String {
    items
        .iter()
        .map(|item| format!("[附件] {}：{}", item.name, item.path))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn append_answer_attachments(existing: &str, items: &[StagedAttachment]) -> String {
    if items.is_empty() {
        return existing.to_string();
    }
    let lines = format_answer_lines(items);
    let trimmed = existing.trim_end();
    if trimmed.is_empty() {
        lines
    } else {
        format!("{trimmed}\n{lines}")
    }
}

pub fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("txt" | "md" | "log" | "csv") => "text/plain",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

pub fn encode_clipboard_image_as_png(
    bytes: &[u8],
    format: gpui_kit::ImageFormat,
) -> Result<(String, String), String> {
    if format == gpui_kit::ImageFormat::Png {
        if bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err("单个附件最大32 MiB".into());
        }
        return Ok(("image/png".into(), STANDARD.encode(bytes)));
    }
    let img = match format {
        gpui_kit::ImageFormat::Jpeg => image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg),
        gpui_kit::ImageFormat::Webp => image::load_from_memory_with_format(bytes, image::ImageFormat::WebP),
        gpui_kit::ImageFormat::Gif => image::load_from_memory_with_format(bytes, image::ImageFormat::Gif),
        gpui_kit::ImageFormat::Bmp => image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp),
        _ => image::load_from_memory(bytes),
    }
    .map_err(|e| format!("无法解码剪贴板图片：{e}"))?;

    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("无法编码剪贴板图片为 PNG：{e}"))?;
    if png.len() > MAX_ATTACHMENT_BYTES {
        return Err("单个附件最大32 MiB".into());
    }
    Ok(("image/png".into(), STANDARD.encode(png)))
}

fn read_file_for_stage(path: &Path) -> Result<(String, String, String), String> {
    let meta = std::fs::metadata(path).map_err(|_| "无法读取附件".to_string())?;
    if !meta.is_file() {
        return Err(format!("只能添加普通文件：{}", path.display()));
    }
    if meta.len() > MAX_ATTACHMENT_BYTES as u64 {
        return Err("单个附件最大32 MiB".into());
    }
    let bytes = std::fs::read(path).map_err(|_| "无法读取附件".to_string())?;
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err("单个附件最大32 MiB".into());
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("附件")
        .to_string();
    let mime = mime_for_path(path).to_string();
    Ok((name, mime, STANDARD.encode(bytes)))
}

enum ClipboardPayload {
    Image { format: gpui_kit::ImageFormat, bytes: Vec<u8> },
    Paths(Vec<PathBuf>),
}

fn extract_clipboard_payload(clipboard: &ClipboardItem) -> Option<ClipboardPayload> {
    for entry in &clipboard.entries {
        if let ClipboardEntry::Image(img) = entry {
            return Some(ClipboardPayload::Image {
                format: img.format,
                bytes: img.bytes.clone(),
            });
        }
    }
    for entry in &clipboard.entries {
        if let ClipboardEntry::ExternalPaths(ext) = entry {
            let paths = ext.paths().to_vec();
            if !paths.is_empty() {
                return Some(ClipboardPayload::Paths(paths));
            }
        }
    }
    None
}

thread_local! {
    static HYDRATED_ATTACHMENT_ROOMS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

pub(crate) fn attachments_pref_key(room: &str) -> String {
    format!("hub.attachments.{room}")
}

pub(crate) fn load_staged_from_prefs(room: &str) -> Vec<StagedAttachment> {
    let Some(raw) = prefs::get(&attachments_pref_key(room)) else {
        return Vec::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<StagedAttachment>>(&raw) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter(|item| !item.id.trim().is_empty() && !item.path.trim().is_empty())
        .take(MAX_ATTACHMENTS)
        .collect()
}

pub(crate) fn save_staged_to_prefs(room: &str, items: &[StagedAttachment]) {
    let key = attachments_pref_key(room);
    if items.is_empty() {
        prefs::remove(&key);
    } else if let Ok(json) = serde_json::to_string(items) {
        prefs::set(&key, &json);
    }
}

fn mark_room_hydrated(room: &str) -> bool {
    HYDRATED_ATTACHMENT_ROOMS.with(|rooms| rooms.borrow_mut().insert(room.to_string()))
}

fn is_room_hydrated(room: &str) -> bool {
    HYDRATED_ATTACHMENT_ROOMS.with(|rooms| rooms.borrow().contains(room))
}

impl Hub {
    /// 启动或首次进入会话时从 `prefs`（`hub.attachments.<room>`）恢复待发附件（G-014）。
    pub fn ensure_staged_hydrated(&mut self, room: &str, cx: &mut Context<Self>) {
        if !mark_room_hydrated(room) || self.pending_attachments.contains_key(room) {
            return;
        }
        let persisted = load_staged_from_prefs(room);
        if !persisted.is_empty() {
            self.pending_attachments.insert(room.to_string(), persisted);
            cx.notify();
        }
    }

    pub fn staged_for(&self, room: &str) -> &[StagedAttachment] {
        self.pending_attachments
            .get(room)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn is_staging(&self, room: &str) -> bool {
        self.staging_attachments.get(room).copied().unwrap_or(0) > 0
    }

    fn begin_staging(&mut self, room: &str, cx: &mut Context<Self>) {
        *self.staging_attachments.entry(room.to_string()).or_insert(0) += 1;
        cx.notify();
    }

    fn end_staging(&mut self, room: &str, cx: &mut Context<Self>) {
        if let Some(count) = self.staging_attachments.get_mut(room) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.staging_attachments.remove(room);
            }
        }
        cx.notify();
    }

    pub fn push_staged_attachments(
        &mut self,
        room: &str,
        items: Vec<StagedAttachment>,
        cx: &mut Context<Self>,
    ) {
        self.ensure_staged_hydrated(room, cx);
        if items.is_empty() {
            return;
        }
        let mut overflow = false;
        let snapshot = {
            let list = self.pending_attachments.entry(room.to_string()).or_default();
            for item in items {
                if list.len() >= MAX_ATTACHMENTS {
                    overflow = true;
                    break;
                }
                if !list.iter().any(|existing| existing.id == item.id) {
                    list.push(item);
                }
            }
            list.clone()
        };
        save_staged_to_prefs(room, &snapshot);
        if overflow {
            self.toast("一条消息最多20个附件", true, cx);
        }
        cx.notify();
    }

    pub fn remove_staged_attachment(&mut self, room: &str, id: &str, cx: &mut Context<Self>) {
        self.ensure_staged_hydrated(room, cx);
        if let Some(list) = self.pending_attachments.get_mut(room) {
            list.retain(|item| item.id != id);
            save_staged_to_prefs(room, list);
            if list.is_empty() {
                self.pending_attachments.remove(room);
            }
        } else {
            save_staged_to_prefs(room, &[]);
        }
        cx.notify();
    }

    pub fn clear_sent_attachments(&mut self, room: &str, sent: &[StagedAttachment]) {
        if sent.is_empty() {
            return;
        }
        if mark_room_hydrated(room) && !self.pending_attachments.contains_key(room) {
            let persisted = load_staged_from_prefs(room);
            if !persisted.is_empty() {
                self.pending_attachments.insert(room.to_string(), persisted);
            }
        }
        if let Some(list) = self.pending_attachments.get_mut(room) {
            list.retain(|item| !sent.iter().any(|s| s.id == item.id));
            save_staged_to_prefs(room, list);
            if list.is_empty() {
                self.pending_attachments.remove(room);
            }
        }
    }

    /// 输入区「＋」按钮：弹出系统文件选择框并调用 `stage_attachment` 暂存附件。
    pub fn pick_attachments_for_room(&mut self, room: String, cx: &mut Context<Self>) {
        if self.staged_for(&room).len() >= MAX_ATTACHMENTS {
            return self.toast("一条消息最多20个附件", true, cx);
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("添加图片或附件".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = rx.await.ok().and_then(|r| r.ok()).flatten().unwrap_or_default();
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.stage_paths_for_room(room, paths, cx);
            });
        })
        .detach();
    }

    pub fn stage_paths_for_room(&mut self, room: String, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.ensure_staged_hydrated(&room, cx);
        let current = self.staged_for(&room).len();
        if current + paths.len() > MAX_ATTACHMENTS {
            return self.toast("一条消息最多20个附件", true, cx);
        }
        self.begin_staging(&room, cx);
        cx.spawn(async move |this, cx| {
            for path in paths {
                let prepared = cx
                    .background_executor()
                    .spawn(async move { read_file_for_stage(&path) })
                    .await;
                let (name, mime, data) = match prepared {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                        continue;
                    }
                };
                let Ok(task) = this.update(cx, |_, cx| {
                    invoke::<StagedAttachment>(
                        cx,
                        "stage_attachment",
                        json!({
                            "conversationId": room,
                            "name": name,
                            "mime": mime,
                            "data": data,
                        }),
                    )
                }) else {
                    break;
                };
                match task.await {
                    Ok(item) => {
                        let _ = this.update(cx, |this, cx| {
                            this.push_staged_attachments(&room, vec![item], cx);
                        });
                    }
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                    }
                }
            }
            let _ = this.update(cx, |this, cx| this.end_staging(&room, cx));
        })
        .detach();
    }

    fn invoke_paste_clipboard_files_for_room(
        &mut self,
        room: String,
        fallback_paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.begin_staging(&room, cx);
        let task = invoke::<Vec<StagedAttachment>>(
            cx,
            "paste_clipboard_files",
            json!({ "conversationId": room }),
        );
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(items) if !items.is_empty() => {
                    let _ = this.update(cx, |this, cx| {
                        this.push_staged_attachments(&room, items, cx);
                    });
                }
                Ok(_) if !fallback_paths.is_empty() => {
                    let _ = this.update(cx, |this, cx| {
                        this.stage_paths_for_room(room.clone(), fallback_paths, cx);
                    });
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                }
            }
            let _ = this.update(cx, |this, cx| this.end_staging(&room, cx));
        })
        .detach();
    }

    /// 输入框 `Ctrl+V` 粘贴拦截：剪贴板有图片转 PNG 调 `stage_attachment`；有文件走 `paste_clipboard_files`（或回退路径读取）。
    pub fn paste_clipboard_for_room(
        &mut self,
        room: String,
        clipboard: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let desktop_only = transport::supports_desktop_only(cx);
        let Some(payload) = extract_clipboard_payload(clipboard) else {
            // 剪贴板既非图片/路径又无纯文本时（如 Windows CF_HDROP），回退请求后端读系统剪贴板文件（G-037）。
            if desktop_only && clipboard.text().is_none_or(|t| t.is_empty()) {
                if self.staged_for(&room).len() >= MAX_ATTACHMENTS {
                    self.toast("一条消息最多20个附件", true, cx);
                } else {
                    self.invoke_paste_clipboard_files_for_room(room, Vec::new(), cx);
                }
            }
            return false;
        };
        match payload {
            ClipboardPayload::Image { format, bytes } => {
                if self.staged_for(&room).len() >= MAX_ATTACHMENTS {
                    self.toast("一条消息最多20个附件", true, cx);
                    return true;
                }
                self.begin_staging(&room, cx);
                cx.spawn(async move |this, cx| {
                    let encoded = cx
                        .background_executor()
                        .spawn(async move { encode_clipboard_image_as_png(&bytes, format) })
                        .await;
                    match encoded {
                        Ok((mime, data)) => {
                            if let Ok(task) = this.update(cx, |_, cx| {
                                invoke::<StagedAttachment>(
                                    cx,
                                    "stage_attachment",
                                    json!({
                                        "conversationId": room,
                                        "name": "粘贴图片.png",
                                        "mime": mime,
                                        "data": data,
                                    }),
                                )
                            }) {
                                match task.await {
                                    Ok(item) => {
                                        let _ = this.update(cx, |this, cx| {
                                            this.push_staged_attachments(&room, vec![item], cx);
                                        });
                                    }
                                    Err(e) => {
                                        let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                        }
                    }
                    let _ = this.update(cx, |this, cx| this.end_staging(&room, cx));
                })
                .detach();
                true
            }
            ClipboardPayload::Paths(paths) => {
                if desktop_only {
                    self.invoke_paste_clipboard_files_for_room(room, paths, cx);
                } else {
                    self.stage_paths_for_room(room, paths, cx);
                }
                true
            }
        }
    }

    /// 协作问答输入区「＋」按钮：选文件暂存并把路径追加进回答文本框。
    pub fn pick_answer_attachments(
        &mut self,
        room: String,
        input: Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("添加图片或附件".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = rx.await.ok().and_then(|r| r.ok()).flatten().unwrap_or_default();
            if paths.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.stage_paths_for_answer(room, paths, input, window, cx);
            });
        })
        .detach();
    }

    fn invoke_paste_clipboard_files_for_answer(
        &mut self,
        room: String,
        input: Entity<TextareaState>,
        fallback_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = invoke::<Vec<StagedAttachment>>(
            cx,
            "paste_clipboard_files",
            json!({ "conversationId": room }),
        );
        cx.spawn_in(window, async move |this, cx| {
            match task.await {
                Ok(items) if !items.is_empty() => {
                    let _ = this.update_in(cx, |_, window, cx| {
                        input.update(cx, |s, cx| {
                            let next = append_answer_attachments(&s.value(), &items);
                            s.set_value(next, window, cx);
                        });
                    });
                }
                Ok(_) if !fallback_paths.is_empty() => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.stage_paths_for_answer(room.clone(), fallback_paths, input, window, cx);
                    });
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                }
            }
        })
        .detach();
    }

    /// 协作问答输入框 `Ctrl+V` 粘贴图片/文件：暂存后追加 `[附件] 名称：路径` 到回答框。
    pub fn paste_clipboard_for_answer(
        &mut self,
        room: String,
        input: Entity<TextareaState>,
        clipboard: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let desktop_only = transport::supports_desktop_only(cx);
        let Some(payload) = extract_clipboard_payload(clipboard) else {
            if desktop_only && clipboard.text().is_none_or(|t| t.is_empty()) {
                self.invoke_paste_clipboard_files_for_answer(room, input, Vec::new(), window, cx);
            }
            return false;
        };
        match payload {
            ClipboardPayload::Image { format, bytes } => {
                cx.spawn_in(window, async move |this, cx| {
                    let encoded = cx
                        .background_executor()
                        .spawn(async move { encode_clipboard_image_as_png(&bytes, format) })
                        .await;
                    match encoded {
                        Ok((mime, data)) => {
                            if let Ok(task) = this.update(cx, |_, cx| {
                                invoke::<StagedAttachment>(
                                    cx,
                                    "stage_attachment",
                                    json!({
                                        "conversationId": room,
                                        "name": "粘贴图片.png",
                                        "mime": mime,
                                        "data": data,
                                    }),
                                )
                            }) {
                                match task.await {
                                    Ok(item) => {
                                        let _ = this.update_in(cx, |_, window, cx| {
                                            input.update(cx, |s, cx| {
                                                let next = append_answer_attachments(&s.value(), &[item]);
                                                s.set_value(next, window, cx);
                                            });
                                        });
                                    }
                                    Err(e) => {
                                        let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                        }
                    }
                })
                .detach();
                true
            }
            ClipboardPayload::Paths(paths) => {
                if desktop_only {
                    self.invoke_paste_clipboard_files_for_answer(room, input, paths, window, cx);
                } else {
                    self.stage_paths_for_answer(room, paths, input, window, cx);
                }
                true
            }
        }
    }

    pub fn stage_paths_for_answer(
        &mut self,
        room: String,
        paths: Vec<PathBuf>,
        input: Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut staged = Vec::new();
            for path in paths {
                let prepared = cx
                    .background_executor()
                    .spawn(async move { read_file_for_stage(&path) })
                    .await;
                let (name, mime, data) = match prepared {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                        continue;
                    }
                };
                let Ok(task) = this.update(cx, |_, cx| {
                    invoke::<StagedAttachment>(
                        cx,
                        "stage_attachment",
                        json!({
                            "conversationId": room,
                            "name": name,
                            "mime": mime,
                            "data": data,
                        }),
                    )
                }) else {
                    break;
                };
                match task.await {
                    Ok(item) => staged.push(item),
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| this.toast(e, true, cx));
                    }
                }
            }
            if !staged.is_empty() {
                let _ = this.update_in(cx, |_, window, cx| {
                    input.update(cx, |s, cx| {
                        let next = append_answer_attachments(&s.value(), &staged);
                        s.set_value(next, window, cx);
                    });
                });
            }
        })
        .detach();
    }
}

/// 统一的「＋」附件按钮样式。
pub fn attach_button(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .text_color(rgb(0x6c6aa8))
        .cursor_pointer()
        .hover(|d| d.bg(rgba(0xffffffb3)))
        .tooltip(ui::hover_tip("添加图片或附件"))
        .child("＋")
}

/// 输入区待发送附件胶囊栏（支持图片缩略图预览与点击 `×` 删除）。
pub fn composer_tray(
    hub: &Hub,
    room: &str,
    thumbs: &Entity<Thumbs>,
    cx: &mut Context<Hub>,
) -> Option<Div> {
    let mut items_owned = hub.staged_for(room).to_vec();
    if items_owned.is_empty() && !hub.pending_attachments.contains_key(room) && !is_room_hydrated(room) {
        let persisted = load_staged_from_prefs(room);
        let room_hydrate = room.to_string();
        let hub_entity = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = hub_entity.update(cx, |this, cx| this.ensure_staged_hydrated(&room_hydrate, cx));
        });
        items_owned = persisted;
    }
    let saving = hub.is_staging(room);
    if items_owned.is_empty() && !saving {
        return None;
    }
    let room_owned = room.to_string();
    let thumbs = thumbs.clone();
    Some(
        div().child(
            div()
                .id(SharedString::from(format!("composer-tray-{room_owned}")))
                .max_h(px(140.))
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .py(px(4.))
                .children(items_owned.into_iter().map(|item| {
                let is_img = item.mime.starts_with("image/");
                let kb = (item.bytes as u64 + 1023) / 1024;
                let path = PathBuf::from(&item.path);
                let preview = is_img.then(|| thumb(&thumbs, &path, cx)).flatten();
                let room_rm = room_owned.clone();
                let id_rm = item.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .max_w(px(260.))
                    .pl(px(8.))
                    .pr(px(5.))
                    .py(px(4.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(rgba(LINE))
                    .bg(rgba(0xffffffb8))
                    .text_color(rgb(0x4b5373))
                    .child(match (is_img, preview) {
                        (true, Some(t)) => img(t)
                            .size(px(28.))
                            .rounded(px(5.))
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        (true, None) => div()
                            .size(px(28.))
                            .rounded(px(5.))
                            .bg(rgba(0x767eac1a))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.))
                            .child("图")
                            .into_any_element(),
                        _ => div().text_size(px(12.)).child("▤").into_any_element(),
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .child(item.name),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(0x7f86a3))
                                    .child(format!("{kb} KB")),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("rm-att-{}", item.id)))
                            .size(px(20.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .text_color(rgb(0x7f86a3))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgba(0xb4473a1f)).text_color(rgb(0xb4473a)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_staged_attachment(&room_rm, &id_rm, cx);
                            }))
                            .child("×"),
                    )
            }))
            .when(saving, |d| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(0x7f86a3))
                        .child("正在保存附件…"),
                )
            }),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        append_answer_attachments, compose_message, encode_clipboard_image_as_png, mime_for_path,
        StagedAttachment,
    };
    use crate::data::strip_attachments;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::path::Path;

    fn sample_att(id: &str, name: &str, mime: &str) -> StagedAttachment {
        StagedAttachment {
            id: id.into(),
            name: name.into(),
            mime: mime.into(),
            bytes: 2049,
            path: format!(r"C:\tmp\{name}"),
        }
    }

    #[test]
    fn compose_message_matches_ts_attachment_block_format() {
        assert_eq!(compose_message(&[], "  你好  "), "你好");
        assert_eq!(compose_message(&[], "   "), "");

        let att = sample_att("a1", "shot.png", "image/png");
        let with_empty_text = compose_message(&[att.clone()], "  ");
        assert!(with_empty_text.starts_with("请查看附件。\n\n```tongxi-attachments\n"));
        assert!(with_empty_text.ends_with("\n```"));

        let (body, parsed) = strip_attachments(&compose_message(&[att], "看看这个"));
        assert_eq!(body, "看看这个");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name.as_ref(), "shot.png");
        assert_eq!(parsed[0].kb, 3);
        assert!(parsed[0].image);
    }

    #[test]
    fn append_answer_attachments_formats_paths() {
        let att = sample_att("a1", "spec.pdf", "application/pdf");
        assert_eq!(
            append_answer_attachments("", std::slice::from_ref(&att)),
            "[附件] spec.pdf：C:\\tmp\\spec.pdf"
        );
        assert_eq!(
            append_answer_attachments("先看这个：", &[att]),
            "先看这个：\n[附件] spec.pdf：C:\\tmp\\spec.pdf"
        );
    }

    #[test]
    fn clipboard_bmp_converts_to_valid_png() {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut bmp = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        let (mime, b64) = encode_clipboard_image_as_png(&bmp, gpui_kit::ImageFormat::Bmp).unwrap();
        assert_eq!(mime, "image/png");
        let decoded = STANDARD.decode(b64).unwrap();
        assert!(decoded.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn mime_infers_common_extensions() {
        assert_eq!(mime_for_path(Path::new("a.PNG")), "image/png");
        assert_eq!(mime_for_path(Path::new("b.jpeg")), "image/jpeg");
        assert_eq!(mime_for_path(Path::new("c.pdf")), "application/pdf");
        assert_eq!(mime_for_path(Path::new("d.bin")), "application/octet-stream");
    }

    #[test]
    fn staged_attachments_persist_in_prefs_and_clear_on_empty() {
        // 偏好是进程级单例：独占并用一次性目录，别读写真实用户目录、别和别的偏好测试互串。
        let prefs_dir = crate::prefs::testing::IsolatedPrefs::new("attachments");
        assert_eq!(
            crate::prefs::current_path(),
            prefs_dir.dir().join("local-storage.json")
        );
        let room = format!("room-{}", uuid::Uuid::new_v4());
        let att1 = sample_att("a1", "shot.png", "image/png");
        let att2 = sample_att("a2", "spec.pdf", "application/pdf");

        super::save_staged_to_prefs(&room, &[att1.clone(), att2.clone()]);
        let loaded = super::load_staged_from_prefs(&room);
        assert_eq!(loaded, vec![att1, att2]);

        super::save_staged_to_prefs(&room, &[]);
        assert_eq!(crate::prefs::get(&super::attachments_pref_key(&room)), None);
        assert!(super::load_staged_from_prefs(&room).is_empty());
    }
}
