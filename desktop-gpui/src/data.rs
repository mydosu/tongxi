//! 界面用的数据整理，不碰后端：agent_timeline.ts（成员会话的条目）、attachments.ts 的附件块、时间格式。

use std::path::PathBuf;

use gpui_kit::SharedString;

use crate::types::{ConversationDetail, RunSnapshot, RunToolEvent, RuntimeSnapshot};

#[derive(Clone, Debug)]
pub struct Attachment { pub name: SharedString, pub path: PathBuf, pub kb: u64, pub image: bool }

/// 一条记录（agent_timeline.ts 的 AgentEntry，加上画的时候要用的东西）。
pub struct Entry {
    pub id: String,
    pub at: i64,
    /// 成员自己的回复；否则是发给它的（你、主脑派活、成员交回、同席通知）。
    pub agent: bool,
    pub author: String,
    pub body: String,
    pub thought: String,
    pub tools: Vec<RunToolEvent>,
    pub status: String,
    pub error: Option<String>,
    pub message_id: Option<String>,
    pub attachments: Vec<Attachment>,
}

pub fn entry_busy(status: &str) -> bool { matches!(status, "starting" | "running" | "cancelling" | "streaming") }

/// 工具调用里不画的几种（agent_timeline.ts 的 toolActivity）。
fn tool_activity(events: &[RunToolEvent]) -> Vec<RunToolEvent> {
    events.iter().filter(|e| !matches!(e.kind.as_str(), "userMessage" | "hookPrompt" | "plan" | "functionCallOutput")).cloned().collect()
}

/// 同一成员可能同时在多个会话回复，只取这个会话的运行。
pub fn runs_in<'a>(runtime: Option<&'a RuntimeSnapshot>, conversation: &str) -> Vec<&'a RunSnapshot> {
    let Some(r) = runtime else { return Vec::new() };
    let all: Vec<&RunSnapshot> = if !r.runs.is_empty() { r.runs.iter().collect() } else { r.active.iter().collect() };
    all.into_iter().filter(|run| run.record.conversation_id == conversation).collect()
}
pub fn busy_in(runtime: Option<&RuntimeSnapshot>, conversation: &str) -> bool {
    runs_in(runtime, conversation).iter().any(|run| entry_busy(&run.record.status))
}

/// agent_timeline.ts：会话里存下的消息，加上这个会话正在进行（或刚结束、还没落库）的那次运行。
// shortcut: 插话（steers）跟着被它打断的回复显示那段没搬，插话现在按自己的时间单独排；回复中途插话的会话才看得出来。
pub fn timeline(agent: &str, chat: &ConversationDetail, runtime: Option<&RuntimeSnapshot>) -> Vec<Entry> {
    let room = &chat.conversation.id;
    let mut rows: Vec<Entry> = chat.messages.iter().map(|m| {
        let (body, attachments) = strip_attachments(&m.content);
        Entry {
            id: format!("message:{}", m.id), at: m.created_at, agent: m.sender_id == agent, author: m.sender_id.clone(), body, thought: m.thought.clone(),
            tools: tool_activity(&m.tool_events), status: m.status.clone(), error: None, message_id: Some(m.id.clone()), attachments,
        }
    }).collect();
    let own = runs_in(runtime, room);
    if let Some(active) = own.iter().find(|r| entry_busy(&r.record.status)).or(own.last()) {
        let key = format!("message:{}", active.record.assistant_message_id);
        let saved = rows.iter().position(|e| e.id == key);
        if entry_busy(&active.record.status) || saved.is_some() {
            let at = saved.map(|i| rows[i].at)
                .or_else(|| chat.messages.iter().find(|m| m.id == active.record.user_message_id).map(|m| m.created_at))
                .unwrap_or(chat.conversation.updated_at);
            let (body, attachments) = strip_attachments(&active.text);
            let entry = Entry {
                id: key, at, agent: true, author: agent.to_string(), body, thought: active.thought.clone(), tools: tool_activity(&active.tool_events),
                status: active.record.status.clone(), error: active.record.error.clone(), message_id: Some(active.record.assistant_message_id.clone()), attachments,
            };
            match saved { Some(i) => rows[i] = entry, None => rows.push(entry) }
        }
    }
    // 先按时间；同一时刻发给成员的排在回复前面。
    rows.sort_by(|a, b| a.at.cmp(&b.at).then((!b.agent).cmp(&(!a.agent))).then(a.id.cmp(&b.id)));
    rows
}

pub fn hm(ms: i64) -> SharedString {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default().into()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Conversation, Message, RunRecord};

    #[test]
    fn strips_attachment_block() {
        let (text, items) = strip_attachments("看图\n\n```tongxi-attachments\n[{\"name\":\"a.png\",\"mime\":\"image/png\",\"bytes\":2049,\"path\":\"C:\\\\a.png\"}]\n```");
        assert_eq!(text, "看图");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kb, 3);
        assert!(items[0].image);
    }

    #[test]
    fn live_run_joins_timeline_after_its_question() {
        let chat = ConversationDetail {
            conversation: Conversation { id: "c".into(), updated_at: 5, ..Default::default() },
            messages: vec![Message { id: "u1".into(), sender_id: "user".into(), content: "问".into(), status: "completed".into(), created_at: 10, ..Default::default() }],
            ..Default::default()
        };
        let run = RunSnapshot { record: RunRecord { conversation_id: "c".into(), user_message_id: "u1".into(), assistant_message_id: "a1".into(), status: "running".into(), ..Default::default() }, text: "答到一半".into(), ..Default::default() };
        let runtime = RuntimeSnapshot { runs: vec![run], ..Default::default() };
        let rows = timeline("claude-win", &chat, Some(&runtime));
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].agent && rows[1].agent);
        assert_eq!(rows[1].body, "答到一半");
        assert!(busy_in(Some(&runtime), "c") && !busy_in(Some(&runtime), "x"));
    }
}
