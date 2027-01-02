//! 界面用的数据整理，不碰后端：agent_timeline.ts（成员会话的条目）、attachments.ts 的附件块、时间格式。

use std::collections::HashMap;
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
    /// 回复中途插的话，按消息 id（agent_timeline.ts 的 steers）：画在被它打断的那个位置。
    pub steers: HashMap<String, Steer>,
}

/// 一次插话：这条消息不再按自己的时间单独排，跟着被它打断的回复显示。
#[derive(Clone, Debug)]
pub struct Steer { pub body: String, pub at: i64, pub author: String, pub status: String }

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
pub fn timeline(agent: &str, chat: &ConversationDetail, runtime: Option<&RuntimeSnapshot>) -> Vec<Entry> {
    let room = &chat.conversation.id;
    let mut rows: Vec<Entry> = chat.messages.iter().map(|m| {
        let (body, attachments) = strip_attachments(&m.content);
        let body = if m.sender_id == agent { visible_question_reply(&body, m.status == "streaming") } else { body };
        Entry {
            id: format!("message:{}", m.id), at: m.created_at, agent: m.sender_id == agent, author: m.sender_id.clone(), body, thought: m.thought.clone(),
            tools: tool_activity(&m.tool_events), status: m.status.clone(), error: None, message_id: Some(m.id.clone()), attachments, steers: HashMap::new(),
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
            let body = visible_question_reply(&body, active.record.status == "streaming");
            let entry = Entry {
                id: key, at, agent: true, author: agent.to_string(), body, thought: active.thought.clone(), tools: tool_activity(&active.tool_events),
                status: active.record.status.clone(), error: active.record.error.clone(), message_id: Some(active.record.assistant_message_id.clone()), attachments, steers: HashMap::new(),
            };
            match saved { Some(i) => rows[i] = entry, None => rows.push(entry) }
        }
    }
    attach_steers(&mut rows);
    // 先按时间；同一时刻发给成员的排在回复前面。
    rows.sort_by(|a, b| a.at.cmp(&b.at).then((!b.agent).cmp(&(!a.agent))).then(a.id.cmp(&b.id)));
    rows
}

// ---------------- 提问块、思考穿插、交回卡片 ----------------

const QUESTION_OPEN: &str = "```tongxi-question";

/// chat_questions.ts 的 visibleQuestionReply：提问块本身不画（卡片另有位置），流式里还没写完的那段也先藏起来。
pub fn visible_question_reply(text: &str, streaming: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(QUESTION_OPEN) {
        out.push_str(&rest[..start]);
        let after = &rest[start + QUESTION_OPEN.len()..];
        match after.find("```") {
            Some(end) => {
                let block = &rest[start..start + QUESTION_OPEN.len() + end + 3];
                let valid = serde_json::from_str::<serde_json::Value>(after[..end].trim())
                    .ok().is_some_and(|v| v.get("question").is_some_and(|q| q.is_string()));
                if !valid { out.push_str(block); }
                rest = &after[end + 3..];
            }
            None => {
                if streaming { return out.trim_end().to_string(); }
                out.push_str(&rest[start..]);
                return out.trim_end().to_string();
            }
        }
    }
    out.push_str(rest);
    out.trim_end().to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowKind { Thought, Text, Steer, Tool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowPart { pub kind: FlowKind, pub text: String }

/// 思考文本里的位置标记：`\x1e<偏移>\x1f` 思考出现在这里；`\x1d<偏移>\x1f` 正文另起一段；
/// `\x1c<偏移>:<消息 id>\x1f` 插话；`\x1b<偏移>:<工具事件 id>\x1f` 一次工具调用。偏移是正文的 UTF-16 长度。
struct Mark { start: usize, end: usize, kind: char, at: usize, id: String }

fn marks(thought: &str) -> Vec<Mark> {
    let b = thought.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let c = b[i];
        if !(0x1b..=0x1e).contains(&c) { i += 1; continue; }
        let Some(rel) = thought[i + 1..].find('\x1f') else { i += 1; continue };
        let inner = &thought[i + 1..i + 1 + rel];
        let digits = |d: &str| !d.is_empty() && d.bytes().all(|x| x.is_ascii_digit());
        let parsed = if c == 0x1b || c == 0x1c { inner.split_once(':').filter(|(d, _)| digits(d)).map(|(d, id)| (d, id.to_string())) }
            else { digits(inner).then(|| (inner, String::new())) };
        match parsed {
            Some((d, id)) => { let end = i + 2 + rel; out.push(Mark { start: i, end, kind: c as char, at: d.parse().unwrap_or(0), id }); i = end; }
            None => i += 1,
        }
    }
    out
}

/// 思考框是纯文本：Codex 的思考摘要是一串加粗小标题，每个标题另起一行并去掉加粗记号。
pub fn tidy_thought(text: &str) -> String {
    let text = text.replace("****", "**\n**");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(a) = rest.find("**") {
        let after = &rest[a + 2..];
        let inner = after.find("**").map(|b| &after[..b]).filter(|s| !s.is_empty() && !s.contains(['*', '\n']));
        match inner {
            Some(s) => { out.push_str(&rest[..a]); out.push_str(s); rest = &after[s.len() + 2..]; }
            None => { out.push_str(&rest[..a + 1]); rest = &rest[a + 1..]; }
        }
    }
    out.push_str(rest);
    out
}

/// 不穿插显示时去掉标记、按段落连起来。
pub fn plain_thought(thought: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    for m in marks(thought) {
        out.push_str(&thought[last..m.start]);
        if m.kind == '\x1e' { out.push_str("\n\n"); }
        last = m.end;
    }
    out.push_str(&thought[last..]);
    tidy_thought(&out).trim().to_string()
}

fn byte_of_utf16(text: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= units { return i; }
        n += c.len_utf16();
    }
    text.len()
}

/// 没有标记时返回 None（沿用「思考块 + 正文」）；有就拆成按时间排的片段。
pub fn thought_flow(thought: &str, body: &str) -> Option<Vec<FlowPart>> {
    if !thought.contains(|c| matches!(c, '\x1b'..='\x1e')) { return None; }
    let mut parts = Vec::new();
    let (mut cursor, mut start) = (0usize, 0usize);
    let say = |at: usize, cursor: &mut usize, parts: &mut Vec<FlowPart>| {
        let end = byte_of_utf16(body, at).max(*cursor).min(body.len());
        let said = body[*cursor..end].trim();
        if !said.is_empty() { parts.push(FlowPart { kind: FlowKind::Text, text: said.to_string() }); }
        *cursor = end;
    };
    let think = |text: &str, parts: &mut Vec<FlowPart>| if !text.trim().is_empty() { parts.push(FlowPart { kind: FlowKind::Thought, text: tidy_thought(text).trim().to_string() }); };
    for m in marks(thought) {
        think(&thought[start..m.start], &mut parts);
        start = m.end;
        say(m.at, &mut cursor, &mut parts);
        match m.kind {
            '\x1c' => parts.push(FlowPart { kind: FlowKind::Steer, text: m.id }),
            '\x1b' => parts.push(FlowPart { kind: FlowKind::Tool, text: m.id }),
            _ => {}
        }
    }
    think(&thought[start..], &mut parts);
    say(usize::MAX, &mut cursor, &mut parts);
    Some(parts)
}

/// 回复的展示片段：穿插的思考 / 正文 / 工具；插话没有对应记录的丢掉，工具没有对应事件的丢掉（agent_transcript.ts 的 filter）。
pub fn flow_of(e: &Entry) -> Option<Vec<FlowPart>> {
    if !e.agent || e.body.contains(QUESTION_OPEN) { return None; }
    thought_flow(&e.thought, &e.body).map(|parts| parts.into_iter()
        .filter(|p| match p.kind { FlowKind::Thought | FlowKind::Text => true, FlowKind::Steer => e.steers.contains_key(&p.text), FlowKind::Tool => e.tools.iter().any(|t| t.event_id == p.text) })
        .collect())
}

/// 回复里插过话的那些消息 id（thought_flow.ts 的 steerIds）。
fn steer_ids(thought: &str) -> Vec<String> {
    marks(thought).into_iter().filter(|m| m.kind == '\x1c').map(|m| m.id).collect()
}

/// 插话跟着被它打断的回复显示，不再按自己的时间排到整条回复后面（agent_timeline.ts）：
/// 从列表里拿掉那条发给成员的消息，挂到回复的 steers 上，画的时候放在插话标记的位置。
pub fn attach_steers(rows: &mut Vec<Entry>) {
    let wanted: Vec<(String, String)> = rows.iter().filter(|r| r.agent && !r.body.contains(QUESTION_OPEN))
        .flat_map(|r| steer_ids(&r.thought).into_iter().map(|id| (r.id.clone(), id)))
        .collect();
    for (owner, id) in wanted {
        let Some(j) = rows.iter().position(|r| !r.agent && r.message_id.as_deref() == Some(id.as_str())) else { continue };
        let said = rows.remove(j);
        if let Some(o) = rows.iter_mut().find(|r| r.id == owner) {
            o.steers.insert(id, Steer { body: said.body, at: said.at, author: said.author, status: said.status });
        }
    }
}

/// 工具状态文字：进行中 / 失败 / 完成。
pub fn tool_status(status: &str) -> &'static str { match status { "running" => "进行中", "failed" => "失败", _ => "完成" } }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffTone { Ok, Warn, Err }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff { pub task: String, pub state: String, pub tone: HandoffTone, pub branch: Option<String>, pub branch_note: Option<String>, pub worktree: Option<String>, pub body: String }

/// handoff.ts 的 parseHandoff：第一行「【成员交回】名字（席位）· 任务 id · 状态」，可选第二行「工作树 路径，分支 名字（备注）」。
pub fn parse_handoff(text: &str) -> Option<Handoff> {
    let mut lines = text.split('\n');
    let first = lines.next()?.trim();
    let rest = first.strip_prefix("【成员交回】")?;
    let open = rest.find('（').filter(|i| *i > 0)?;
    let after_open = &rest[open + '（'.len_utf8()..];
    let close = after_open.find('）').filter(|i| *i > 0)?;
    let rest = after_open[close + '）'.len_utf8()..].trim_start().strip_prefix('·')?.trim_start();
    let rest = rest.strip_prefix("任务")?;
    if !rest.starts_with(char::is_whitespace) { return None; }
    let rest = rest.trim_start();
    let task_end = rest.find(char::is_whitespace)?;
    let (task, rest) = (&rest[..task_end], rest[task_end..].trim_start().strip_prefix('·')?.trim());
    if rest.is_empty() { return None; }
    let state = rest.to_string();
    let tone = if state.starts_with("失败") { HandoffTone::Err } else if state.contains('停') { HandoffTone::Warn } else { HandoffTone::Ok };
    let mut tail: Vec<&str> = lines.collect();
    let (mut worktree, mut branch, mut branch_note) = (None, None, None);
    if let Some(info) = tail.first().and_then(|l| parse_tree_line(l.trim())) {
        (worktree, branch, branch_note) = (Some(info.0), Some(info.1), info.2);
        tail.remove(0);
    }
    Some(Handoff { task: task.to_string(), state, tone, branch, branch_note, worktree, body: tail.join("\n").trim().to_string() })
}

fn parse_tree_line(line: &str) -> Option<(String, String, Option<String>)> {
    let rest = line.strip_prefix("工作树")?;
    if !rest.starts_with(char::is_whitespace) { return None; }
    let (path, rest) = rest.trim_start().split_once("，分支")?;
    if path.is_empty() || !rest.starts_with(char::is_whitespace) { return None; }
    let rest = rest.trim_start();
    let name_end = rest.find(|c: char| c == '（' || c.is_whitespace()).unwrap_or(rest.len());
    if name_end == 0 { return None; }
    let (branch, note) = (&rest[..name_end], rest[name_end..].trim());
    if note.is_empty() { return Some((path.to_string(), branch.to_string(), None)); }
    let note = note.strip_prefix('（')?.strip_suffix('）').filter(|n| !n.is_empty())?;
    Some((path.to_string(), branch.to_string(), Some(note.to_string())))
}

pub fn hm(ms: i64) -> SharedString {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default().into()
}

/// 会话列表里的时间：今天写时刻，昨天写「昨天」，一周内写星期，再早写月/日，隔了大半年写年/月。
pub fn list_time(ms: i64, now: chrono::DateTime<chrono::Local>) -> SharedString {
    use chrono::{Datelike, TimeZone};
    let Some(t) = chrono::Local.timestamp_millis_opt(ms).single() else { return SharedString::default() };
    match (now.date_naive() - t.date_naive()).num_days() {
        ..=0 => hm(ms),
        1 => "昨天".into(),
        2..=6 => ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][t.weekday().num_days_from_monday() as usize].into(),
        7..=270 => format!("{}/{}", t.month(), t.day()).into(),
        _ => format!("{}/{}", t.year(), t.month()).into(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Conversation, Message, RunRecord, RunToolEvent};

    #[test]
    fn list_time_reads_like_a_person_would_write_it() {
        use chrono::{Duration, Local, TimeZone};
        let now = Local.with_ymd_and_hms(2027, 1, 2, 9, 30, 0).unwrap();
        let at = |t: chrono::DateTime<Local>| super::list_time(t.timestamp_millis(), now).to_string();
        assert_eq!(at(now - Duration::minutes(25)), "09:05");
        assert_eq!(at(now - Duration::hours(10)), "昨天");
        assert_eq!(at(now - Duration::days(3)), "周三");
        assert_eq!(at(now - Duration::days(20)), "12/13");
        assert_eq!(at(now - Duration::days(400)), "2025/11");
    }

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

    #[test]
    fn steer_shows_inside_the_reply_it_interrupted() {
        // 回复写到「先看」时插话 u2，之后接着写「再派」：插话不再单独排到整条回复后面。
        let chat = ConversationDetail {
            conversation: Conversation { id: "c".into(), updated_at: 5, ..Default::default() },
            messages: vec![
                Message { id: "u1".into(), sender_id: "user".into(), content: "问".into(), status: "completed".into(), created_at: 10, ..Default::default() },
                Message { id: "a1".into(), sender_id: "claude-win".into(), content: "先看再派".into(), thought: "\x1c2:u2\x1f".into(), status: "completed".into(), created_at: 11, ..Default::default() },
                Message { id: "u2".into(), sender_id: "user".into(), content: "派 hydrogen".into(), status: "completed".into(), created_at: 12, ..Default::default() },
            ],
            ..Default::default()
        };
        let rows = timeline("claude-win", &chat, None);
        assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["message:u1", "message:a1"]);
        assert_eq!(rows[1].steers["u2"].body, "派 hydrogen");
        let flow = flow_of(&rows[1]).unwrap();
        assert_eq!(flow.iter().map(|p| (p.kind, p.text.as_str())).collect::<Vec<_>>(),
            vec![(FlowKind::Text, "先看"), (FlowKind::Steer, "u2"), (FlowKind::Text, "再派")]);
    }

    #[test]
    fn question_blocks_are_hidden_but_bad_ones_kept() {
        let good = "回答完了\n```tongxi-question\n{\"question\":\"选哪个？\",\"options\":[\"a\"]}\n```\n尾巴";
        assert_eq!(visible_question_reply(good, false), "回答完了\n\n尾巴");
        // 流式里还没写完的那段先藏起来，别把半个 JSON 画出来。
        assert_eq!(visible_question_reply("半截\n```tongxi-question\n{\"question\":\"还没写完", true), "半截");
        // 不是合法提问块的代码块原样留着。
        assert!(visible_question_reply("```tongxi-question\n不是 JSON\n```", false).contains("不是 JSON"));
    }

    #[test]
    fn member_timeline_hides_question_block_but_keeps_your_text() {
        let q = "答\n```tongxi-question\n{\"question\":\"x\"}\n```";
        let chat = ConversationDetail {
            conversation: Conversation { id: "c".into(), ..Default::default() },
            messages: vec![
                Message { id: "a".into(), sender_id: "claude-win".into(), content: q.into(), status: "completed".into(), created_at: 2, ..Default::default() },
                Message { id: "u".into(), sender_id: "user".into(), content: q.into(), status: "completed".into(), created_at: 1, ..Default::default() },
            ],
            ..Default::default()
        };
        let rows = timeline("claude-win", &chat, None);
        assert_eq!(rows[0].body, q);
        assert_eq!(rows[1].body, "答");
    }

    #[test]
    fn thought_flow_interleaves_tools_in_time_order() {
        // 先想「先想」，正文出到第 2 个字时调用工具 t1，再想「后想」，最后说完剩下的。
        let flow = thought_flow("\x1e0\x1f先想\x1b2:t1\x1f后想", "AB说完CD").unwrap();
        let kinds: Vec<_> = flow.iter().map(|p| (p.kind, p.text.as_str())).collect();
        assert_eq!(kinds, vec![(FlowKind::Thought, "先想"), (FlowKind::Text, "AB"), (FlowKind::Tool, "t1"), (FlowKind::Thought, "后想"), (FlowKind::Text, "说完CD")]);
        assert!(thought_flow("没有标记的思考", "正文").is_none());
        // 偏移按 UTF-16 数：一个 emoji 占 2。
        let flow = thought_flow("\x1d2\x1f", "😀x").unwrap();
        assert_eq!(flow[0].text, "😀");
        assert_eq!(flow[1].text, "x");
        assert_eq!(plain_thought("\x1e0\x1f**查看**甲\x1b1:t\x1f\x1e1\x1f乙"), "查看甲\n\n乙");
    }

    #[test]
    fn flow_drops_unknown_tools_and_skips_question_replies() {
        let tool = |id: &str| RunToolEvent { event_id: id.into(), ..Default::default() };
        let mut e = Entry { id: "m".into(), at: 0, agent: true, author: "a".into(), body: "好".into(), thought: "\x1b1:t1\x1f\x1b1:gone\x1f".into(), tools: vec![tool("t1")], status: "completed".into(), error: None, message_id: None, attachments: vec![], steers: HashMap::new() };
        let flow = flow_of(&e).unwrap();
        assert_eq!(flow.iter().filter(|p| p.kind == FlowKind::Tool).map(|p| p.text.as_str()).collect::<Vec<_>>(), vec!["t1"]);
        e.body = "```tongxi-question\n{}".into();
        assert!(flow_of(&e).is_none());
    }

    #[test]
    fn parses_handoff_card() {
        let h = parse_handoff("【成员交回】Claude（克大姐）· 任务 12e2ebda · 做完，已提交\n工作树 D:\\wt\\a，分支 tongxi/a（比主线多 2 个提交）\n\n正文第一行\n第二行").unwrap();
        assert_eq!((h.task.as_str(), h.state.as_str(), h.tone), ("12e2ebda", "做完，已提交", HandoffTone::Ok));
        assert_eq!(h.branch.as_deref(), Some("tongxi/a"));
        assert_eq!(h.branch_note.as_deref(), Some("比主线多 2 个提交"));
        assert_eq!(h.worktree.as_deref(), Some("D:\\wt\\a"));
        assert_eq!(h.body, "正文第一行\n第二行");
        assert_eq!(parse_handoff("【成员交回】甲（乙）· 任务 t1 · 失败：x").unwrap().tone, HandoffTone::Err);
        assert_eq!(parse_handoff("【成员交回】甲（乙）· 任务 t1 · 被停下").unwrap().tone, HandoffTone::Warn);
        assert!(parse_handoff("普通消息").is_none());
        // 没有工作树行时第二行属于正文。
        assert_eq!(parse_handoff("【成员交回】甲（乙）· 任务 t1 · 做完\n正文").unwrap().body, "正文");
    }
}
