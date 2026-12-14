//! 后端返回的数据结构：照 src/types.ts（字段名一字不改，和后端 serde 输出同形）。
//! 页面拿 transport::invoke 的结果反序列化成这些；只读副本后备（snapshot.rs）序列化同样的结构。
//! 缺字段一律给默认值，后端加字段不会让旧前端解析失败（和 TS 里可选字段一样宽松）。
#![allow(dead_code)] // 照 types.ts 整套搬，有些字段这几页还没用到

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub role: String,
    pub location: String,
    pub accent: String,
    pub status: String,
    /// 用户换过的头像或原生图标（data URL）；没有就画字母头像。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    /// direct | group
    pub kind: String,
    pub archived: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub members: Vec<String>,
    pub message_count: i64,
    pub preview: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunToolEvent {
    pub event_id: String,
    pub kind: String,
    pub title: String,
    pub input: Option<String>,
    pub output: Option<String>,
    pub status: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub content: String,
    pub thought: String,
    pub tool_events: Vec<RunToolEvent>,
    /// local_only | pending | delivered | streaming | completed | interrupted | failed
    pub status: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Project { pub id: String, pub name: String, pub root: String, pub summary_enabled: bool, pub created_at: i64 }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleChoice { pub agent: String, pub model: Option<String>, pub effort: Option<String> }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectAgentChat {
    pub group_conversation_id: String,
    pub agent_id: String,
    pub conversation_id: String,
    pub label: Option<String>,
    /// 后端算好的显示名：起过名就是它，否则成员名（多个会话时带编号）。
    pub name: String,
    pub opened_by_coordinator: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectTeamMessage {
    pub id: String,
    pub project_id: String,
    pub conversation_id: String,
    pub workflow_id: Option<String>,
    pub attempt_id: Option<String>,
    pub source_message_id: Option<String>,
    pub sender_agent: Option<String>,
    pub kind: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub agent_id: String,
    pub session_key: String,
    pub native_session_id: Option<String>,
    pub native_cwd: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub profile: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRecord {
    pub discussion_id: Option<String>,
    pub round: Option<i64>,
    pub agent_id: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub id: String,
    pub conversation_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
    /// starting | running | cancelling | completed | interrupted | failed
    pub status: String,
    pub native_thread_id: Option<String>,
    pub native_turn_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Discussion {
    pub id: String,
    pub conversation_id: String,
    pub user_message_id: String,
    pub participants: Vec<String>,
    pub rounds: i64,
    pub status: String,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub turns: Vec<RunRecord>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatQuestion {
    pub id: String,
    pub conversation_id: String,
    pub run_id: String,
    pub message_id: String,
    pub agent_id: String,
    pub prompt: String,
    pub options: Vec<String>,
    pub status: String,
    pub mode: String,
    pub answer: Option<String>,
    pub delivery: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConversationDetail {
    pub conversation: Conversation,
    pub messages: Vec<Message>,
    pub discussions: Vec<Discussion>,
    pub project: Option<Project>,
    pub project_coordinator: Option<RoleChoice>,
    pub project_grants: String,
    pub spend_cap: BTreeMap<String, f64>,
    pub permission_tier: String,
    pub project_accept: String,
    pub project_agent_chats: Vec<ProjectAgentChat>,
    pub project_team_messages: Vec<ProjectTeamMessage>,
    pub chat_questions: Vec<ChatQuestion>,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppInfo { pub version: String, pub milestone: i64, pub database_path: String, pub hud_shortcut: bool, pub autoconnect: Option<bool> }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelOption { pub id: String, pub name: String, pub provider_id: Option<String>, pub provider_name: Option<String>, pub efforts: Vec<String>, pub default_effort: Option<String> }

/// RunRecord 加上流式中的正文、思考、工具调用（RuntimeSnapshot.active / runs 的元素）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunSnapshot {
    #[serde(flatten)]
    pub record: RunRecord,
    pub text: String,
    pub thought: String,
    pub tool_events: Vec<RunToolEvent>,
}

/// codex_status / claude_status / … 以及 `<key>-state` 事件的 payload。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeSnapshot {
    pub models: Vec<ModelOption>,
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    pub revision: u64,
    /// disconnected | connecting | connected
    pub connection: String,
    pub executable: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
    pub active: Option<RunSnapshot>,
    pub runs: Vec<RunSnapshot>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Inquiry {
    pub id: String,
    pub conversation_id: String,
    pub workflow_id: Option<String>,
    pub key: String,
    pub asked_by: String,
    pub question: String,
    pub background: String,
    pub options: Vec<String>,
    pub default_choice: Option<String>,
    pub reversible: bool,
    /// open | answered | withdrawn
    pub status: String,
    pub answer: Option<String>,
    pub seen: bool,
    pub created_at: i64,
    pub answered_at: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnAvatars { pub user: Option<String>, pub conversations: BTreeMap<String, String> }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Background { pub id: String, pub name: String, pub mode: String, pub thumb: String, pub created_at: i64, pub focus: Option<f64> }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingChatQuestion { pub kind: Option<String>, pub id: String, pub conversation_id: String, pub agent_id: String, pub group_id: Option<String> }

/// discussion-state 事件的 payload：`{ revision, discussion }`（只用到 discussion）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscussionEvent { pub revision: u64, pub discussion: Discussion }
