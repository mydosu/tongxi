//! 只读副本后备：网关连不上（测试版没起）时，按命令名从库副本里取数据，返回和 Tauri 命令同形的 JSON。
//! 查询照抄后端（store.rs / project_store.rs / project_sessions.rs / avatars.rs）。连接是 SQLITE_OPEN_READ_ONLY，
//! 写命令一律报错；后端 get_conversation 里顺手补建成员会话（ensure_project_agent_chats）这一步也不做。

use std::{collections::HashMap, sync::Mutex};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use serde_json::{json, Value};

use crate::types::*;

pub type Result<T> = std::result::Result<T, String>;

// store::agents() 的固定表：id、默认名、副标题、角色说明、位置、强调色
const AGENTS: [(&str, &str, &str, &str, &str, &str); 7] = [
    ("hermes-win", "Hermes", "Hermes Agent", "本机 Hermes，使用它自己配置的模型、工具、MCP 与插件", "Windows", "amber"),
    ("codex-win", "Codex", "Codex CLI", "本机 Codex，使用它自己配置的模型、工具、MCP 与插件", "Windows", "green"),
    ("dsh-win", "DSH", "DeepSeek Harness", "本机 DSH，使用它自己的原生工具，以及它自己配置的模型与 Key", "Windows", "blue"),
    ("claude-win", "Claude", "Claude Code", "本机 Claude Code，使用它自己配置的模型、工具、MCP 与插件", "Windows", "orange"),
    ("opencode-win", "OpenCode", "OpenCode", "本机 OpenCode，使用它自己配置的模型、工具、MCP 与插件", "Windows", "teal"),
    ("antigravity-win", "Antigravity", "Antigravity", "本机 Antigravity，使用它自己配置的模型与工具", "Windows", "violet"),
    ("albion-wsl", "陪伴", "陪伴", "WSL 上的陪伴", "WSL", "pink"),
];

pub fn base_agent(agent: &str) -> &str {
    match agent.rsplit_once('-') {
        Some((head, tail)) if tail == "brain" || tail.parse::<u32>().is_ok() => head,
        _ => agent,
    }
}

struct Hub { db: Connection, meta: HashMap<String, String> }

/// 只读副本后端。rusqlite 的连接不能跨线程共享，套一把锁。
pub struct Snapshot { hub: Mutex<Hub>, path: String }

impl Snapshot {
    pub fn open(path: &str) -> Result<Self> { Ok(Self { hub: Mutex::new(Hub::open(path)?), path: path.to_string() }) }
}

/// 运行时 key（codex、claude…）→ 成员 id。
fn agent_of(key: &str) -> Option<&'static str> {
    Some(match key { "codex" => "codex-win", "claude" => "claude-win", "hermes" => "hermes-win", "dsh" => "dsh-win", "opencode" => "opencode-win", "antigravity" => "antigravity-win", "albion" => "albion-wsl", _ => return None })
}

impl crate::transport::Backend for Snapshot {
    fn call(&self, cmd: &str, args: &Value) -> Result<Value> {
        let hub = self.hub.lock().map_err(|_| "副本暂不可用".to_string())?;
        let s = |k: &str| args[k].as_str().unwrap_or("").to_string();
        let out = |v: std::result::Result<Value, serde_json::Error>| v.map_err(|e| e.to_string());
        match cmd {
            "app_info" => out(serde_json::to_value(hub.app_info())),
            "leader_name" if args.get("name").map_or(true, Value::is_null) => Ok(json!(hub.leader_name())),
            "list_agents" => out(serde_json::to_value(hub.list_agents())),
            "own_avatars" => out(serde_json::to_value(hub.own_avatars())),
            "list_conversations" => out(serde_json::to_value(hub.list_conversations(&s("search"), args["archived"].as_bool().unwrap_or(false))?)),
            "get_conversation" => out(serde_json::to_value(hub.get_conversation(&s("id"))?)),
            "project_inquiries" => out(serde_json::to_value(hub.project_inquiries(&s("conversationId"))?)),
            "list_backgrounds" => out(serde_json::to_value(hub.list_backgrounds()?)),
            "background_image" => Ok(json!(hub.background_image(&s("id"))?)),
            c => match c.strip_suffix("_status").and_then(agent_of) {
                Some(agent) => out(serde_json::to_value(hub.agent_status(agent))),
                None => Err(format!("现在连的是只读副本（同席测试版没连上），不能执行「{cmd}」")),
            },
        }
    }
    fn stream_events(&self, _send: &dyn Fn(String, Value)) {}
    fn describe(&self) -> String { format!("只读副本 {}", self.path) }
}

impl Hub {
    fn open(path: &str) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("打不开库副本 {path}：{e}"))?;
        let meta = {
            let mut q = db.prepare("SELECT key,value FROM metadata").map_err(|e| e.to_string())?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
            rows.filter_map(std::result::Result::ok).collect()
        };
        Ok(Self { db, meta })
    }
    fn meta(&self, key: &str) -> Option<&str> { self.meta.get(key).map(String::as_str) }

    // ---------- 命令 ----------

    fn app_info(&self) -> AppInfo {
        const CONF: &str = include_str!("../../src-tauri/tauri.conf.json");
        AppInfo { milestone: 7, database_path: String::new(), hud_shortcut: false, autoconnect: Some(false), version: CONF.split("\"version\"").nth(1).and_then(|s| s.split('"').nth(1)).unwrap_or("").into() }
    }

    fn leader_name(&self) -> String { self.meta("leader_name").unwrap_or("Leader").to_string() }

    fn list_agents(&self) -> Vec<Agent> {
        AGENTS.iter().map(|(id, _name, subtitle, role, location, accent)| Agent {
            id: id.to_string(), name: self.member_name(id), subtitle: subtitle.to_string(), role: role.to_string(),
            location: location.to_string(), accent: accent.to_string(), status: "not_connected".into(),
            avatar: self.meta(&format!("agent_avatar:{id}")).map(str::to_string).or_else(|| native_avatar(id)),
        }).collect()
    }

    fn own_avatars(&self) -> OwnAvatars {
        OwnAvatars {
            user: self.meta("user_avatar").map(str::to_string),
            conversations: self.meta.iter().filter_map(|(k, v)| k.strip_prefix("conversation_avatar:").map(|id| (id.to_string(), v.clone()))).collect(),
        }
    }

    /// 未归档 / 归档的会话，不含项目成员会话；按最近活动，再套用户拖出来的顺序（store.list + arrange）。
    fn list_conversations(&self, search: &str, archived: bool) -> Result<Vec<Conversation>> {
        if search.chars().count() > 120 { return Err("搜索内容过长".into()); }
        let mut q = self.db.prepare(
            "SELECT id FROM conversations c WHERE archived=?1 AND NOT EXISTS (SELECT 1 FROM project_agent_chats pchat WHERE pchat.conversation_id=c.id) AND (
                ?2='' OR instr(lower(title),lower(?2))>0 OR EXISTS (SELECT 1 FROM messages m WHERE m.conversation_id=c.id AND instr(lower(m.content),lower(?2))>0)
             ) ORDER BY updated_at DESC,rowid DESC").map_err(|e| e.to_string())?;
        let mut ids: Vec<String> = q.query_map(params![archived, search.trim()], |r| r.get(0)).map_err(|e| e.to_string())?.filter_map(std::result::Result::ok).collect();
        let order: Vec<String> = self.meta("conversation_order").and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        if !order.is_empty() {
            let rank: HashMap<&str, usize> = order.iter().enumerate().map(|(i, id)| (id.as_str(), i + 1)).collect();
            ids.sort_by_key(|id| rank.get(id.as_str()).copied().unwrap_or(0));
        }
        ids.iter().map(|id| self.conversation(id)).collect()
    }

    fn get_conversation(&self, id: &str) -> Result<ConversationDetail> {
        let conversation = self.conversation(id)?;
        let mut q = self.db.prepare("SELECT id,conversation_id,sender_id,content,status,created_at,thought FROM messages WHERE conversation_id=?1 ORDER BY sequence").map_err(|e| e.to_string())?;
        let mut messages: Vec<Message> = q.query_map([id], |r| Ok(Message {
            id: r.get(0)?, conversation_id: r.get(1)?, sender_id: r.get(2)?, content: r.get(3)?, status: r.get(4)?, created_at: r.get(5)?, thought: r.get(6)?, tool_events: Vec::new(),
        })).map_err(|e| e.to_string())?.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())?;
        // 后端是每条消息各查一次 runs；这里一次取齐再分给各条，结果一样。
        let mut q = self.db.prepare(
            "SELECT r.assistant_message_id,e.event_id,e.kind,e.title,e.input,e.output,e.status,e.created_at FROM runs r JOIN run_tool_events e ON e.run_id=r.id
             WHERE r.conversation_id=?1 ORDER BY e.created_at,e.event_id").map_err(|e| e.to_string())?;
        let mut events: HashMap<String, Vec<RunToolEvent>> = HashMap::new();
        for row in q.query_map([id], |r| Ok((r.get::<_, String>(0)?, RunToolEvent { event_id: r.get(1)?, kind: r.get(2)?, title: r.get(3)?, input: r.get(4)?, output: r.get(5)?, status: r.get(6)?, created_at: r.get(7)? }))).map_err(|e| e.to_string())? {
            let (message, event) = row.map_err(|e| e.to_string())?;
            events.entry(message).or_default().push(event);
        }
        for m in &mut messages { if let Some(e) = events.remove(&m.id) { m.tool_events = e; } }
        // 没带：sessions、discussions、chat_questions、项目设置几项（这几页用不到时为空）。
        Ok(ConversationDetail {
            conversation,
            messages,
            project: self.conversation_project(id),
            project_agent_chats: self.project_agent_chats(id)?,
            project_team_messages: self.team_messages(id)?,
            ..Default::default()
        })
    }

    fn project_inquiries(&self, conversation_id: &str) -> Result<Vec<Inquiry>> {
        let mut q = self.db.prepare(
            "SELECT id,conversation_id,workflow_id,key,asked_by,question,background,options,default_choice,reversible,status,answer,seen,created_at,answered_at
             FROM project_inquiries WHERE conversation_id=?1 ORDER BY created_at DESC").map_err(|e| e.to_string())?;
        let rows = q.query_map([conversation_id], |r| Ok(Inquiry {
            id: r.get(0)?, conversation_id: r.get(1)?, workflow_id: r.get(2)?, key: r.get(3)?, asked_by: r.get(4)?, question: r.get(5)?, background: r.get(6)?,
            options: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(), default_choice: r.get(8)?, reversible: r.get(9)?, status: r.get(10)?,
            answer: r.get(11)?, seen: r.get(12)?, created_at: r.get(13)?, answered_at: r.get(14)?,
        })).map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }

    fn list_backgrounds(&self) -> Result<Vec<Background>> {
        let mut q = self.db.prepare("SELECT id,name,mode,thumb,created_at,focus FROM backgrounds ORDER BY created_at").map_err(|e| e.to_string())?;
        let rows = q.query_map([], |r| Ok(Background { id: r.get(0)?, name: r.get(1)?, mode: r.get(2)?, thumb: r.get(3)?, created_at: r.get(4)?, focus: r.get(5)? })).map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }

    fn background_image(&self, id: &str) -> Result<String> {
        self.db.query_row("SELECT image FROM backgrounds WHERE id=?1", [id], |r| r.get(0)).optional().map_err(|e| e.to_string())?.ok_or_else(|| "背景不存在".into())
    }

    /// codex_status 等：每个会话最近一次运行（RuntimeSnapshot.runs）。连接状态在运行时里，副本里没有，记成 disconnected。
    fn agent_status(&self, agent: &str) -> RuntimeSnapshot {
        let runs = self.db.prepare(
            "SELECT id,agent_id,conversation_id,user_message_id,assistant_message_id,status,error,model,reasoning_effort FROM runs WHERE rowid IN
               (SELECT max(rowid) FROM runs WHERE agent_id=?1 OR agent_id LIKE ?1 || '-%' GROUP BY conversation_id,agent_id)")
            .and_then(|mut q| q.query_map([agent], |r| Ok(RunSnapshot { record: RunRecord {
                id: r.get(0)?, agent_id: r.get(1)?, conversation_id: r.get(2)?, user_message_id: r.get(3)?, assistant_message_id: r.get(4)?, status: r.get(5)?,
                error: r.get(6)?, model: r.get(7)?, reasoning_effort: r.get(8)?, ..Default::default() }, ..Default::default() }))
                .map(|rows| rows.filter_map(std::result::Result::ok).collect()))
            .unwrap_or_default();
        RuntimeSnapshot { connection: "disconnected".into(), runs, ..Default::default() }
    }

    // ---------- 后端内部查询的同款 ----------

    fn member_name(&self, agent: &str) -> String {
        self.meta(&format!("agent_name:{agent}")).map(str::to_string)
            .unwrap_or_else(|| AGENTS.iter().find(|a| a.0 == agent).map(|a| a.1).unwrap_or(agent).to_string())
    }

    fn conversation(&self, id: &str) -> Result<Conversation> {
        let mut c = self.db.query_row(
            "SELECT id,title,kind,archived,created_at,updated_at,(SELECT count(*) FROM messages WHERE conversation_id=conversations.id),
                COALESCE((SELECT substr(content,1,100) FROM messages WHERE conversation_id=conversations.id ORDER BY sequence DESC LIMIT 1),'')
             FROM conversations WHERE id=?1", [id],
            |r| Ok(Conversation { id: r.get(0)?, title: r.get(1)?, kind: r.get(2)?, archived: r.get(3)?, created_at: r.get(4)?, updated_at: r.get(5)?, members: Vec::new(), message_count: r.get(6)?, preview: r.get(7)? }),
        ).optional().map_err(|e| e.to_string())?.ok_or("会话不存在")?;
        let mut q = self.db.prepare("SELECT agent_id FROM members WHERE conversation_id=?1 ORDER BY position").map_err(|e| e.to_string())?;
        c.members = q.query_map([id], |r| r.get(0)).map_err(|e| e.to_string())?.filter_map(std::result::Result::ok).collect();
        Ok(c)
    }

    fn conversation_project(&self, id: &str) -> Option<Project> {
        self.db.query_row(
            "SELECT p.id,p.name,p.root,p.summary_enabled,p.created_at FROM conversation_projects cp JOIN projects p ON p.id=cp.project_id WHERE cp.conversation_id=?1", [id],
            |r| Ok(Project { id: r.get(0)?, name: r.get(1)?, root: r.get(2)?, summary_enabled: r.get(3)?, created_at: r.get(4)? }),
        ).optional().ok().flatten()
    }

    /// project_store::project_agent_chats：只列仍在群里的成员；主脑只列当前那一条（project_brain::brain_agent）、排最前。
    fn project_agent_chats(&self, group: &str) -> Result<Vec<ProjectAgentChat>> {
        let Some(project) = self.conversation_project(group) else { return Ok(Vec::new()) };
        let mut q = self.db.prepare(
            "SELECT c.group_conversation_id,c.agent_id,c.conversation_id,COALESCE(NULLIF(s.label,''),n.label),s.temporary_for IS NOT NULL FROM project_agent_chats c
             LEFT JOIN project_seats s ON s.conversation_id=c.group_conversation_id AND s.seat_id=c.agent_id
             LEFT JOIN project_member_names n ON n.conversation_id=c.group_conversation_id AND n.agent_id=c.agent_id
             WHERE c.project_id=?1 AND c.group_conversation_id=?2
             ORDER BY CASE WHEN c.agent_id LIKE 'codex-win%' THEN 0 WHEN c.agent_id LIKE 'hermes-win%' THEN 1 WHEN c.agent_id LIKE 'dsh-win%' THEN 2 ELSE 3 END,c.agent_id").map_err(|e| e.to_string())?;
        let mut chats: Vec<ProjectAgentChat> = q.query_map(params![project.id, group], |r| Ok(ProjectAgentChat {
            group_conversation_id: r.get(0)?, agent_id: r.get(1)?, conversation_id: r.get(2)?, label: r.get(3)?, name: String::new(),
            opened_by_coordinator: r.get::<_, Option<bool>>(4)?.unwrap_or(false),
        })).map_err(|e| e.to_string())?.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())?;
        let members = self.conversation(group)?.members;
        let chosen: Option<String> = self.db.query_row("SELECT json_extract(settings,'$.agent') FROM project_coordinator_settings WHERE conversation_id=?1", [group], |r| r.get(0)).optional().ok().flatten();
        let brain = chosen.filter(|a| members.contains(a))
            .or_else(|| ["claude-win", "codex-win", "hermes-win", "dsh-win", "opencode-win", "antigravity-win"].iter().find(|a| members.iter().any(|m| m == *a)).map(|a| a.to_string()))
            .map(|b| format!("{b}-brain"));
        chats.retain(|c| members.iter().any(|m| m == base_agent(&c.agent_id)) && (!c.agent_id.ends_with("-brain") || brain.as_deref() == Some(c.agent_id.as_str())));
        chats.sort_by_key(|c| !c.agent_id.ends_with("-brain"));
        for c in &mut chats { c.name = self.seat_name(group, &c.agent_id); }
        Ok(chats)
    }

    /// project_sessions::seat_name
    fn seat_name(&self, room: &str, seat: &str) -> String {
        if seat.ends_with("-brain") { return self.leader_name(); }
        let base = base_agent(seat);
        let custom: Option<String> = if base == seat {
            self.db.query_row("SELECT label FROM project_member_names WHERE conversation_id=?1 AND agent_id=?2", params![room, seat], |r| r.get(0)).optional().ok().flatten()
        } else {
            self.db.query_row("SELECT label FROM project_seats WHERE conversation_id=?1 AND seat_id=?2", params![room, seat], |r| r.get(0)).optional().ok().flatten()
        };
        if let Some(label) = custom.filter(|l: &String| !l.is_empty()) { return label; }
        let several = self.db.query_row("SELECT count(*) FROM project_seats WHERE conversation_id=?1 AND seat_id LIKE ?2", params![room, format!("{base}-%")], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0;
        match (base == seat, several) {
            (true, false) => self.member_name(seat),
            (true, true) => format!("{} 1号", self.member_name(seat)),
            _ => format!("{} {}号", self.member_name(base), seat.rsplit('-').next().unwrap_or("")),
        }
    }

    /// project_store::team_messages：只取公开的（recipient_agent 为空）。
    fn team_messages(&self, id: &str) -> Result<Vec<ProjectTeamMessage>> {
        let mut q = self.db.prepare(
            "SELECT id,project_id,conversation_id,workflow_id,attempt_id,source_message_id,sender_agent,message_kind,content,created_at FROM project_team_messages
             WHERE conversation_id=?1 AND recipient_agent IS NULL ORDER BY created_at,id").map_err(|e| e.to_string())?;
        let rows = q.query_map([id], |r| Ok(ProjectTeamMessage {
            id: r.get(0)?, project_id: r.get(1)?, conversation_id: r.get(2)?, workflow_id: r.get(3)?, attempt_id: r.get(4)?, source_message_id: r.get(5)?,
            sender_agent: r.get(6)?, kind: r.get(7)?, content: r.get(8)?, created_at: r.get(9)?,
        })).map_err(|e| "团队消息读取失败".to_string() + &e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }
}

/// avatars::native：内置三张 SVG（编进来）；Hermes、DSH 读本机安装目录里的图标（只读）。返回 SVG 的 data URL。
/// 后端给 claude / antigravity / dsh / opencode 垫了一块白色圆角底（on_tile），这里一样。
fn native_avatar(agent: &str) -> Option<String> {
    use base64::Engine;
    let url = |svg: &str| format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(without_style(svg)));
    let tile = |inner: String| url(&format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#ffffff"/><image href="{inner}" x="12" y="12" width="40" height="40"/></svg>"##));
    let local = std::env::var("LOCALAPPDATA").ok()?;
    match agent {
        "codex-win" => Some(url(include_str!("../../crates/tongxi-core/src/native_avatars/codex-color.svg"))),
        "claude-win" => Some(tile(url(include_str!("../../crates/tongxi-core/src/native_avatars/claudecode-color.svg")))),
        "antigravity-win" => Some(tile(url(include_str!("../../crates/tongxi-core/src/native_avatars/antigravity-color.svg")))),
        "opencode-win" => Some(tile(url(include_str!("../../crates/tongxi-core/src/native_avatars/opencode.svg")))),
        "hermes-win" => std::fs::read_to_string(format!(r"{local}\hermes\hermes-agent\assets\icon-master.svg")).ok().filter(|t| t.len() < 200_000 && t.contains("<svg")).map(|t| url(&t)),
        "dsh-win" => std::fs::read_dir(format!(r"{local}\local.personal.agenthub\managed-services\dsh-win\slots")).ok()?
            .filter_map(std::result::Result::ok)
            .find_map(|s| std::fs::read_to_string(s.path().join(r"node_modules\@deepseek-ai\dsh-web-frontend\dist\favicon.svg")).ok())
            .map(|t| tile(url(&t))),
        _ => None,
    }
}

/// avatars::without_style：去掉随系统深色模式变色的 <style>。
fn without_style(svg: &str) -> String {
    match (svg.find("<style"), svg.find("</style>")) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &svg[..a], &svg[b + 8..]),
        _ => svg.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::base_agent;
    #[test]
    fn base_of_seats() {
        assert_eq!(base_agent("claude-win-brain"), "claude-win");
        assert_eq!(base_agent("dsh-win-2"), "dsh-win");
        assert_eq!(base_agent("hermes-win"), "hermes-win");
    }
}
