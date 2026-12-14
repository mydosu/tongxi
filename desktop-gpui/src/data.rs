//! 从库副本读侧栏和会话：口径照 src-tauri 的 store.list / project_agent_chats / seat_name，以及 main.ts 的 renderList。

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use gpui_kit::{Image, ImageFormat, ImageSource, RenderImage, SharedString};
use rusqlite::{params, Connection, OptionalExtension};

pub struct Room { pub agent: String, pub conv: String, pub name: SharedString, pub busy: bool, pub count: usize }

pub struct Conv {
    pub id: String,
    pub title: SharedString,
    pub direct: bool,
    pub members: Vec<String>,
    pub preview: SharedString,
    pub time: Option<SharedString>, // 没有消息时是 None（显示小圆点）
    pub rooms: Vec<Room>,
    pub project: SharedString,
    /// 协作问答里还开着的问题数（侧栏「N 问」角标）
    pub inquiries: usize,
}

pub struct Attachment { pub name: SharedString, pub path: PathBuf, pub kb: u64, pub image: bool }

pub struct Entry {
    pub seq: i64,
    pub agent: bool,
    pub own: bool,
    pub label: SharedString,
    pub time: SharedString,
    pub live: &'static str,
    pub thought: bool,
    pub share: bool,
    pub body: SharedString,
    pub attachments: Vec<Attachment>,
}

pub enum Face { Image(ImageSource), Tile(ImageSource), Color(u32, SharedString), Letter(SharedString) }

const NAMES: [(&str, &str, &str); 7] = [
    ("hermes-win", "Hermes", "Hermes Agent"), ("codex-win", "Codex", "Codex CLI"), ("dsh-win", "DSH", "DeepSeek Harness"),
    ("claude-win", "Claude", "Claude Code"), ("opencode-win", "OpenCode", "OpenCode"), ("antigravity-win", "Antigravity", "Antigravity"),
    ("albion-wsl", "陪伴", "陪伴"),
];

pub fn base(agent: &str) -> &str {
    match agent.rsplit_once('-') {
        Some((head, tail)) if tail == "brain" || tail.parse::<u32>().is_ok() => head,
        _ => agent,
    }
}

pub fn hm(ms: i64) -> SharedString {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default().into()
}

pub struct Store { pub db: Connection, meta: HashMap<String, String>, faces: HashMap<String, Arc<Face>> }

impl Store {
    pub fn open(path: &str) -> Self {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).expect("打不开库副本");
        let meta = {
            let mut q = db.prepare("select key, value from metadata").unwrap();
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().filter_map(Result::ok).collect()
        };
        Self { db, meta, faces: HashMap::new() }
    }
    pub fn meta(&self, key: &str) -> Option<&str> { self.meta.get(key).map(String::as_str) }

    pub fn leader(&self) -> String { self.meta("leader_name").unwrap_or("Leader").to_string() }
    /// 成员本身的名字（「成员与服务」里那个）。
    pub fn member_name(&self, agent: &str) -> String {
        self.meta(&format!("agent_name:{agent}")).map(str::to_string)
            .unwrap_or_else(|| NAMES.iter().find(|n| n.0 == agent).map(|n| n.1).unwrap_or(agent).to_string())
    }
    pub fn subtitle(&self, agent: &str) -> &'static str { NAMES.iter().find(|n| n.0 == agent).map(|n| n.2).unwrap_or("") }
    /// 项目里这个席位的名字（seat_name）：主脑叫 Leader，自定义名优先，同一成员多开时编号。
    fn seat_name(&self, room: &str, seat: &str) -> String {
        if seat.ends_with("-brain") { return self.leader(); }
        let custom: Option<String> = if base(seat) == seat {
            self.db.query_row("select label from project_member_names where conversation_id=?1 and agent_id=?2", params![room, seat], |r| r.get(0)).optional().ok().flatten()
        } else {
            self.db.query_row("select label from project_seats where conversation_id=?1 and seat_id=?2", params![room, seat], |r| r.get(0)).optional().ok().flatten()
        };
        if let Some(label) = custom.filter(|l: &String| !l.is_empty()) { return label; }
        let several: bool = self.db.query_row("select count(*) from project_seats where conversation_id=?1 and seat_id like ?2", params![room, format!("{}-%", base(seat))], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0;
        match (base(seat) == seat, several) {
            (true, false) => self.member_name(seat),
            (true, true) => format!("{} 1号", self.member_name(seat)),
            _ => format!("{} {}号", self.member_name(base(seat)), seat.rsplit('-').next().unwrap_or("")),
        }
    }

    fn members(&self, id: &str) -> Vec<String> {
        let mut q = self.db.prepare("select agent_id from members where conversation_id=?1 order by position").unwrap();
        q.query_map([id], |r| r.get(0)).unwrap().filter_map(Result::ok).collect()
    }
    fn last_status(&self, conv: &str) -> Option<String> {
        self.db.query_row("select status from messages where conversation_id=?1 order by sequence desc limit 1", [conv], |r| r.get(0)).optional().ok().flatten()
    }

    fn rooms(&self, group: &str, members: &[String]) -> Vec<Room> {
        let mut q = self.db.prepare(
            "select agent_id, conversation_id, (select count(*) from messages m where m.conversation_id=c.conversation_id) from project_agent_chats c where group_conversation_id=?1
             order by case when agent_id like 'codex-win%' then 0 when agent_id like 'hermes-win%' then 1 when agent_id like 'dsh-win%' then 2 else 3 end, agent_id").unwrap();
        let rows: Vec<(String, String, i64)> = q.query_map([group], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().filter_map(Result::ok).collect();
        // 主脑只列当前那一条（project_brain::brain_agent：项目设置里选的，否则按偏好取第一个在群里的成员）。
        let chosen: Option<String> = self.db.query_row("select json_extract(settings,'$.agent') from project_coordinator_settings where conversation_id=?1", [group], |r| r.get(0)).optional().ok().flatten();
        let brain = chosen.filter(|a| members.contains(a)).or_else(|| {
            ["claude-win", "codex-win", "hermes-win", "dsh-win", "opencode-win", "antigravity-win"].iter().find(|a| members.iter().any(|m| m == *a)).map(|a| a.to_string())
        });
        let mut rooms: Vec<Room> = rows.into_iter()
            .filter(|(a, _, _)| members.iter().any(|m| m == base(a)) && (!a.ends_with("-brain") || brain.as_deref().map(|b| format!("{b}-brain")).as_deref() == Some(a.as_str())))
            .map(|(agent, conv, count)| Room { name: self.seat_name(group, &agent).into(), busy: self.last_status(&conv).as_deref() == Some("streaming"), agent, conv, count: count as usize })
            .collect();
        rooms.sort_by_key(|r| !r.agent.ends_with("-brain"));
        rooms
    }

    /// 侧栏：未归档、不含项目成员会话；按最近活动，再套用户拖出来的顺序（store.list + arrange）。
    pub fn conversations(&self) -> Vec<Conv> {
        let mut q = self.db.prepare(
            "select id, title, kind, updated_at, (select count(*) from messages where conversation_id=c.id),
                coalesce((select substr(content,1,100) from messages where conversation_id=c.id order by sequence desc limit 1),'')
             from conversations c where archived=0 and not exists (select 1 from project_agent_chats p where p.conversation_id=c.id)
             order by updated_at desc, rowid desc").unwrap();
        let rows: Vec<(String, String, String, i64, i64, String)> =
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap().filter_map(Result::ok).collect();
        let order: Vec<String> = self.meta("conversation_order").and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        let rank: HashMap<&str, usize> = order.iter().enumerate().map(|(i, id)| (id.as_str(), i + 1)).collect();
        let mut rows = rows;
        rows.sort_by_key(|r| rank.get(r.0.as_str()).copied().unwrap_or(0));
        rows.into_iter().map(|(id, title, kind, updated, count, preview)| {
            let members = self.members(&id);
            let direct = kind == "direct";
            let preview = strip_attachments(&preview).0;
            let preview = if !preview.trim().is_empty() { preview } else if direct {
                members.first().map(|m| self.subtitle(m)).unwrap_or("").to_string()
            } else { format!("{} 位成员 · 新的讨论", members.len()) };
            let rooms = if direct { Vec::new() } else { self.rooms(&id, &members) };
            let project: String = self.db.query_row("select p.name from conversation_projects cp join projects p on p.id=cp.project_id where cp.conversation_id=?1", [&id], |r| r.get(0)).optional().ok().flatten().unwrap_or_else(|| title.clone());
            let inquiries: i64 = self.db.query_row("select count(*) from project_inquiries where conversation_id=?1 and status='open'", [&id], |r| r.get(0)).unwrap_or(0);
            Conv { id, title: title.into(), direct, members, preview: preview.replace('\n', " ").into(), time: (count > 0).then(|| hm(updated)), rooms, project: project.into(), inquiries: inquiries as usize }
        }).collect()
    }

    /// 项目成员会话的全部条目（agent_timeline.ts：发送者是这位成员就是回复，其余是发给它的）。
    pub fn entries(&self, conv: &str, agent: &str) -> Vec<Entry> {
        let leader = self.leader();
        let mut q = self.db.prepare("select sequence, sender_id, content, created_at, status, thought from messages where conversation_id=?1 order by sequence").unwrap();
        q.query_map([conv], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?)))
            .unwrap().filter_map(Result::ok).map(|(seq, sender, content, at, status, thought)| {
                let is_agent = sender == agent;
                let label = match sender.as_str() {
                    "user" => "你".to_string(), "hub" => "同席".to_string(),
                    s if s.ends_with("-brain") => leader.clone(),
                    s => self.member_name(base(s)),
                };
                let (body, attachments) = strip_attachments(&content);
                Entry {
                    seq, agent: is_agent, own: sender == "user", label: label.into(), time: hm(at),
                    live: match status.as_str() { "streaming" => "正在处理…", "interrupted" => "已中断", _ => "" },
                    thought: is_agent && !thought.trim().is_empty(), share: is_agent && status == "completed",
                    body: body.into(), attachments,
                }
            }).collect()
    }

    /// 头像：自定义（纯色/图片）> 原生图标（codex 自带底色；claude、antigravity、dsh 垫白底）> 首字。
    pub fn face(&mut self, agent: &str) -> Arc<Face> {
        let key = base(agent).to_string();
        if let Some(f) = self.faces.get(&key) { return f.clone(); }
        let letter: SharedString = self.member_name(&key).chars().next().unwrap_or('·').to_string().into();
        let face = match self.meta(&format!("agent_avatar:{key}")).map(str::to_string) {
            Some(v) if v.starts_with("color:#") => Face::Color(u32::from_str_radix(&v[7..13], 16).unwrap_or(0x8c84c2) << 8 | 0xff, letter),
            Some(v) => data_image(&v).map(Face::Image).unwrap_or(Face::Letter(letter)),
            None => native(&key).unwrap_or(Face::Letter(letter)),
        };
        let face = Arc::new(face);
        self.faces.insert(key, face.clone());
        face
    }
    pub fn conversation_face(&self, id: &str) -> Option<Face> {
        let v = self.meta(&format!("conversation_avatar:{id}"))?;
        if let Some(hex) = v.strip_prefix("color:#") { return Some(Face::Color(u32::from_str_radix(hex, 16).ok()? << 8 | 0xff, "".into())); }
        data_image(v).map(Face::Image)
    }
}

/// 去掉 ```tongxi-attachments 块（attachments.ts 的 attachmentText），返回正文和附件。
pub fn strip_attachments(content: &str) -> (String, Vec<Attachment>) {
    let open = "```tongxi-attachments\n";
    let Some(start) = content.find(open) else { return (content.to_string(), Vec::new()) };
    let rest = &content[start + open.len()..];
    let Some(end) = rest.find("\n```") else { return (content.to_string(), Vec::new()) };
    let items: Vec<serde_json::Value> = serde_json::from_str(&rest[..end]).unwrap_or_default();
    let attachments = items.iter().map(|v| Attachment {
        name: v["name"].as_str().unwrap_or("").to_string().into(),
        path: PathBuf::from(v["path"].as_str().unwrap_or("")),
        kb: (v["bytes"].as_u64().unwrap_or(0) + 1023) / 1024,
        image: v["mime"].as_str().unwrap_or("").starts_with("image/"),
    }).collect();
    let text = format!("{}{}", &content[..start], &rest[end + 4..]);
    (text.trim().to_string(), attachments)
}

fn data_image(url: &str) -> Option<ImageSource> {
    use base64::Engine;
    let (head, b64) = url.split_once(',')?;
    let format = match head.trim_start_matches("data:image/").split(';').next()? {
        "png" => ImageFormat::Png, "jpeg" | "jpg" => ImageFormat::Jpeg, "webp" => ImageFormat::Webp, "gif" => ImageFormat::Gif, "svg+xml" => ImageFormat::Svg, _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    if format == ImageFormat::Svg { return svg(std::str::from_utf8(&bytes).ok()?); }
    Some(Arc::new(Image::from_bytes(format, bytes)).into())
}

/// SVG 头像按 96px 栅格化一次（够 35px @2x）。交给 gpui 的 img() 会按 SVG 自己写的尺寸 ×2 栅格化：
/// 写 1em 的（Claude、Codex、Antigravity）只有 32px、放大发糊，Hermes 那张 1024 的成了 2048×2048、一张 16 MB。
pub fn svg(text: &str) -> Option<ImageSource> {
    // 去掉随系统深色模式变色的 <style>（avatars.rs 的 without_style）。
    let text = match (text.find("<style"), text.find("</style>")) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &text[..a], &text[b + 8..]),
        _ => text.to_string(),
    };
    let tree = resvg::usvg::Tree::from_str(&text, &resvg::usvg::Options::default()).ok()?;
    const SIDE: u32 = 96;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(SIDE, SIDE)?;
    let size = tree.size();
    let scale = SIDE as f32 / size.width().max(size.height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut buffer = image::RgbaImage::from_raw(SIDE, SIDE, pixmap.take())?;
    for p in buffer.chunks_exact_mut(4) { gpui_kit::swap_rgba_pa_to_bgra(p); }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])).into())
}

/// avatars.rs 的 native：内置三张 SVG 直接编进来；Hermes、DSH 读本机安装目录里的图标（只读）。
fn native(agent: &str) -> Option<Face> {
    let local = std::env::var("LOCALAPPDATA").ok()?;
    match agent {
        "codex-win" => svg(include_str!("../../src-tauri/src/native_avatars/codex-color.svg")).map(Face::Image),
        "claude-win" => svg(include_str!("../../src-tauri/src/native_avatars/claudecode-color.svg")).map(Face::Tile),
        "antigravity-win" => svg(include_str!("../../src-tauri/src/native_avatars/antigravity-color.svg")).map(Face::Tile),
        "opencode-win" => svg(include_str!("../../src-tauri/src/native_avatars/opencode.svg")).map(Face::Tile),
        "hermes-win" => std::fs::read_to_string(format!(r"{local}\hermes\hermes-agent\assets\icon-master.svg")).ok().and_then(|t| svg(&t)).map(Face::Image),
        "dsh-win" => {
            let slots = std::fs::read_dir(format!(r"{local}\local.personal.agenthub\managed-services\dsh-win\slots")).ok()?;
            slots.filter_map(Result::ok)
                .find_map(|s| std::fs::read_to_string(s.path().join(r"node_modules\@deepseek-ai\dsh-web-frontend\dist\favicon.svg")).ok())
                .and_then(|t| svg(&t)).map(Face::Tile)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strips_attachment_block() {
        let (text, items) = strip_attachments("看图\n\n```tongxi-attachments\n[{\"name\":\"a.png\",\"mime\":\"image/png\",\"bytes\":2049,\"path\":\"C:\\\\a.png\"}]\n```");
        assert_eq!(text, "看图");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kb, 3);
        assert!(items[0].image);
    }
    #[test]
    fn base_agent() {
        assert_eq!(base("claude-win-brain"), "claude-win");
        assert_eq!(base("dsh-win-2"), "dsh-win");
        assert_eq!(base("hermes-win"), "hermes-win");
    }
}
