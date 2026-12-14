//! 会话、消息、附件、提问与派活相关命令（S4d 主阵地）。

use super::{
    parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY,
    MAX_LARGE_BODY,
};
use crate::core::Core;
use crate::store::{Agent, Conversation, ConversationDetail, Message, Store};
use crate::{
    albion, attachments, avatars, brain_watch, chat_questions, claude, clients, codex,
    conversation_cleanup, dsh, hermes, project_brain, project_requests, project_store,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

const fn entry(
    name: &'static str,
    access: Access,
    exec: ExecMode,
    max_body: u64,
    handler: fn(&Core, Value) -> Result<Value, DispatchError>,
) -> CommandEntry {
    CommandEntry {
        name,
        access,
        exec,
        max_body,
        handler,
    }
}

pub const ENTRIES: &[CommandEntry] = &[
    // S3 试点 2 条
    entry("list_conversations", Access::Read, ExecMode::Fast, MAX_BODY, dispatch_list_conversations),
    entry("stop_brain_job", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_stop_brain_job),
    // S4d 迁入 29 条
    entry("list_agents", Access::Read, ExecMode::Fast, MAX_BODY, dispatch_list_agents),
    entry("set_conversation_order", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_set_conversation_order),
    entry("get_conversation", Access::Read, ExecMode::Fast, MAX_BODY, dispatch_get_conversation),
    entry("share_project_agent_message", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_share_project_agent_message),
    entry("remove_conversation_item", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_remove_conversation_item),
    entry("pending_chat_questions", Access::Read, ExecMode::Fast, MAX_BODY, dispatch_pending_chat_questions),
    entry("cancel_chat_question", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_cancel_chat_question),
    entry("stage_attachment", Access::Write, ExecMode::Fast, MAX_LARGE_BODY, dispatch_stage_attachment),
    entry("attachment_data", Access::Read, ExecMode::Fast, MAX_BODY, dispatch_attachment_data),
    entry("local_image", Access::Read, ExecMode::Fast, MAX_BODY, dispatch_local_image),
    entry("reveal_file", Access::DesktopOnly, ExecMode::Fast, MAX_BODY, dispatch_reveal_file),
    entry("paste_clipboard_files", Access::DesktopOnly, ExecMode::Fast, MAX_BODY, dispatch_paste_clipboard_files),
    entry("answer_chat_question", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_answer_chat_question),
    entry("project_inquiries", Access::Read, ExecMode::Blocking, MAX_BODY, dispatch_project_inquiries),
    entry("answer_project_inquiry", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_answer_project_inquiry),
    entry("brain_live_jobs", Access::Read, ExecMode::Blocking, MAX_BODY, dispatch_brain_live_jobs),
    entry("brain_overview", Access::Read, ExecMode::Blocking, MAX_BODY, dispatch_brain_overview),
    entry("cancel_project_request", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_cancel_project_request),
    entry("remove_brain_items", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_remove_brain_items),
    entry("brain_watch_action", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_brain_watch_action),
    entry("create_conversation", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_create_conversation),
    entry("rename_conversation", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_rename_conversation),
    entry("archive_conversation", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_archive_conversation),
    entry("delete_conversation", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_delete_conversation),
    entry("update_group_members", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_update_group_members),
    entry("save_local_message", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_save_local_message),
    entry("open_agent_client", Access::DesktopOnly, ExecMode::Blocking, MAX_BODY, dispatch_open_agent_client),
    entry("native_sessions", Access::Read, ExecMode::Blocking, MAX_BODY, dispatch_native_sessions),
    entry("attach_native_session", Access::Write, ExecMode::Fast, MAX_BODY, dispatch_attach_native_session),
];

// ── 共享参数类型 ──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdsArgs {
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdArgs {
    conversation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdArgs {
    agent_id: String,
}

// ── 成员 & 会话列表 / 详情 / 排序 ──

pub fn list_agents(core: &Core) -> Vec<Agent> {
    let (companion, names, faces) = match core.store.lock() {
        Ok(store) => (
            Some(store.companion()),
            crate::store::agents()
                .into_iter()
                .map(|agent| (agent.id.clone(), store.member_name(&agent.id)))
                .collect::<Vec<_>>(),
            crate::store::agents()
                .into_iter()
                .map(|agent| (agent.id.clone(), store.custom_avatar(&agent.id)))
                .collect::<Vec<_>>(),
        ),
        Err(_) => (None, Vec::new(), Vec::new()),
    };
    crate::store::agents()
        .into_iter()
        .map(|mut agent| {
            if let Some(name) = names
                .iter()
                .find(|(id, _)| *id == agent.id)
                .map(|(_, name)| name.clone())
            {
                agent.name = name;
            }
            // 头像：用户换过的 > 成员的原生图标 > 无（界面画字母头像）。
            agent.avatar = faces
                .iter()
                .find(|(id, _)| *id == agent.id)
                .and_then(|(_, face)| face.clone())
                .or_else(|| avatars::native(&agent.id, Some(&core.directory)));
            if let (true, Some(config)) = (agent.id == "albion-wsl", &companion) {
                agent.name = config.name.clone();
                agent.subtitle = config.subtitle.clone();
                agent.avatar = config.avatar.clone();
                agent.location = "陪伴".into();
                agent.role = if config.configured {
                    "通过它自己的服务对话，人格、记忆与工具都在那边".into()
                } else {
                    "还没有接入：在「成员与服务」里配置你的陪伴".into()
                };
            }
            agent
        })
        .collect()
}

fn dispatch_list_agents(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(list_agents(core)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListConversationsArgs {
    search: String,
    archived: bool,
}

pub fn list_conversations(
    core: &Core,
    search: &str,
    archived: bool,
) -> Result<Vec<Conversation>, String> {
    core.with_store(|store| store.list(search, archived))
}

fn dispatch_list_conversations(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ListConversationsArgs = parse_args(args)?;
    to_json(list_conversations(core, &a.search, a.archived))
}

pub fn set_conversation_order(core: &Core, ids: &[String]) -> Result<(), String> {
    core.with_store(|store| store.set_conversation_order(ids))
}

fn dispatch_set_conversation_order(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: IdsArgs = parse_args(args)?;
    to_json(set_conversation_order(core, &a.ids))
}

pub fn get_conversation(core: &Core, id: &str) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.ensure_project_agent_chats(id)?;
        store.detail(id)
    })
}

fn dispatch_get_conversation(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: IdArgs = parse_args(args)?;
    to_json(get_conversation(core, &a.id))
}

// ── 会话增删改 / 分享 / 成员调整 ──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareProjectAgentMessageArgs {
    group_id: String,
    agent_chat_id: String,
    message_id: String,
}

pub fn share_project_agent_message(
    core: &Core,
    group_id: &str,
    agent_chat_id: &str,
    message_id: &str,
) -> Result<project_store::TeamMessage, String> {
    core.with_store(|store| store.share_project_agent_message(group_id, agent_chat_id, message_id))
}

fn dispatch_share_project_agent_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ShareProjectAgentMessageArgs = parse_args(args)?;
    to_json(share_project_agent_message(
        core,
        &a.group_id,
        &a.agent_chat_id,
        &a.message_id,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveConversationItemArgs {
    conversation_id: String,
    kind: String,
    id: String,
}

pub fn remove_conversation_item(
    core: &Core,
    conversation_id: &str,
    kind: &str,
    id: &str,
) -> Result<conversation_cleanup::RemovedItem, String> {
    core.with_store(|store| store.remove_conversation_item(conversation_id, kind, id))
}

fn dispatch_remove_conversation_item(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RemoveConversationItemArgs = parse_args(args)?;
    to_json(remove_conversation_item(core, &a.conversation_id, &a.kind, &a.id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateConversationArgs {
    title: String,
    kind: String,
    members: Vec<String>,
}

pub fn create_conversation(
    core: &Core,
    title: &str,
    kind: &str,
    members: &[String],
) -> Result<Conversation, String> {
    core.with_store(|store| store.create(title, kind, members))
}

fn dispatch_create_conversation(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: CreateConversationArgs = parse_args(args)?;
    to_json(create_conversation(core, &a.title, &a.kind, &a.members))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameConversationArgs {
    id: String,
    title: String,
}

pub fn rename_conversation(core: &Core, id: &str, title: &str) -> Result<Conversation, String> {
    core.with_store(|store| store.rename(id, title))
}

fn dispatch_rename_conversation(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RenameConversationArgs = parse_args(args)?;
    to_json(rename_conversation(core, &a.id, &a.title))
}

#[allow(clippy::too_many_arguments)]
pub fn guard_all_with<T>(
    albion: &albion::Brain,
    dsh: &dsh::Runtime,
    claude: &claude::Runtime,
    codex: &codex::Runtime,
    hermes: &hermes::Runtime,
    opencode: &hermes::Runtime,
    antigravity: &hermes::Runtime,
    id: &str,
    action: impl FnOnce(&mut Store) -> Result<T, String>,
) -> Result<T, String> {
    albion.guard(id, || {
        dsh.guard(id, || {
            claude.guard(id, || {
                hermes.guard(id, || {
                    opencode.guard(id, || antigravity.guard(id, || codex.mutate(id, action)))
                })
            })
        })
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveConversationArgs {
    id: String,
    archived: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn archive_conversation_with(
    albion: &albion::Brain,
    dsh: &dsh::Runtime,
    claude: &claude::Runtime,
    codex: &codex::Runtime,
    hermes: &hermes::Runtime,
    opencode: &hermes::Runtime,
    antigravity: &hermes::Runtime,
    id: &str,
    archived: bool,
) -> Result<Conversation, String> {
    guard_all_with(albion, dsh, claude, codex, hermes, opencode, antigravity, id, |store| {
        store.archive(id, archived)
    })
}

pub fn archive_conversation(core: &Core, id: &str, archived: bool) -> Result<Conversation, String> {
    core.guard_all(id, |store| store.archive(id, archived))
}

fn dispatch_archive_conversation(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ArchiveConversationArgs = parse_args(args)?;
    to_json(archive_conversation(core, &a.id, a.archived))
}

#[allow(clippy::too_many_arguments)]
pub fn delete_conversation_with(
    albion: &albion::Brain,
    dsh: &dsh::Runtime,
    claude: &claude::Runtime,
    codex: &codex::Runtime,
    hermes: &hermes::Runtime,
    opencode: &hermes::Runtime,
    antigravity: &hermes::Runtime,
    id: &str,
) -> Result<(), String> {
    guard_all_with(albion, dsh, claude, codex, hermes, opencode, antigravity, id, |store| {
        store.delete(id)
    })
}

pub fn delete_conversation(core: &Core, id: &str) -> Result<(), String> {
    core.guard_all(id, |store| store.delete(id))
}

fn dispatch_delete_conversation(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: IdArgs = parse_args(args)?;
    to_json(delete_conversation(core, &a.id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateGroupMembersArgs {
    id: String,
    members: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn update_group_members_with(
    albion: &albion::Brain,
    dsh: &dsh::Runtime,
    claude: &claude::Runtime,
    codex: &codex::Runtime,
    hermes: &hermes::Runtime,
    opencode: &hermes::Runtime,
    antigravity: &hermes::Runtime,
    id: &str,
    members: &[String],
) -> Result<Conversation, String> {
    guard_all_with(albion, dsh, claude, codex, hermes, opencode, antigravity, id, |store| {
        store.replace_members(id, members)
    })
}

pub fn update_group_members(
    core: &Core,
    id: &str,
    members: &[String],
) -> Result<Conversation, String> {
    core.guard_all(id, |store| store.replace_members(id, members))
}

fn dispatch_update_group_members(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: UpdateGroupMembersArgs = parse_args(args)?;
    to_json(update_group_members(core, &a.id, &a.members))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveLocalMessageArgs {
    conversation_id: String,
    message_id: String,
    content: String,
}

pub fn save_local_message(
    core: &Core,
    conversation_id: &str,
    message_id: &str,
    content: &str,
) -> Result<Message, String> {
    core.with_store(|store| store.save_message(conversation_id, message_id, content))
}

fn dispatch_save_local_message(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: SaveLocalMessageArgs = parse_args(args)?;
    to_json(save_local_message(
        core,
        &a.conversation_id,
        &a.message_id,
        &a.content,
    ))
}

// ── 附件 & 本机文件/剪贴板（部分桌面专属）──

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StageAttachmentArgs {
    conversation_id: String,
    name: String,
    mime: String,
    data: String,
}

pub fn stage_attachment(
    core: &Core,
    conversation_id: &str,
    name: &str,
    mime: &str,
    data: &str,
) -> Result<attachments::Attachment, String> {
    core.with_store(|store| store.stage_attachment(conversation_id, name, mime, data))
}

fn dispatch_stage_attachment(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: StageAttachmentArgs = parse_args(args)?;
    to_json(stage_attachment(
        core,
        &a.conversation_id,
        &a.name,
        &a.mime,
        &a.data,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentDataArgs {
    conversation_id: String,
    attachment_id: String,
}

pub fn attachment_data(
    core: &Core,
    conversation_id: &str,
    attachment_id: &str,
) -> Result<String, String> {
    core.with_store(|store| store.attachment_data(conversation_id, attachment_id))
}

fn dispatch_attachment_data(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AttachmentDataArgs = parse_args(args)?;
    to_json(attachment_data(core, &a.conversation_id, &a.attachment_id))
}

pub fn local_image(path: &str) -> Result<String, String> {
    attachments::local_image(path)
}

fn dispatch_local_image(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: PathArgs = parse_args(args)?;
    to_json(local_image(&a.path))
}

pub fn reveal_file(path: &str) -> Result<(), String> {
    attachments::reveal_file(path)
}

fn dispatch_reveal_file(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: PathArgs = parse_args(args)?;
    to_json(reveal_file(&a.path))
}

pub fn paste_clipboard_files(
    core: &Core,
    conversation_id: &str,
) -> Result<Vec<attachments::Attachment>, String> {
    core.with_store(|store| store.paste_clipboard_files(conversation_id))
}

fn dispatch_paste_clipboard_files(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(paste_clipboard_files(core, &a.conversation_id))
}

// ── 提问面板（私聊提问 & 项目询答）──

pub fn pending_chat_questions(core: &Core) -> Result<Vec<chat_questions::Pending>, String> {
    core.with_store(|store| store.pending_chat_questions())
}

fn dispatch_pending_chat_questions(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(pending_chat_questions(core))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelChatQuestionArgs {
    conversation_id: String,
    question_id: String,
}

pub fn cancel_chat_question(
    core: &Core,
    conversation_id: &str,
    question_id: &str,
) -> Result<(), String> {
    core.with_store(|store| store.cancel_chat_question(conversation_id, question_id))
}

fn dispatch_cancel_chat_question(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: CancelChatQuestionArgs = parse_args(args)?;
    to_json(cancel_chat_question(core, &a.conversation_id, &a.question_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerChatQuestionArgs {
    conversation_id: String,
    question_id: String,
    content: String,
}

pub fn answer_chat_question(
    core: &Core,
    conversation_id: &str,
    question_id: &str,
    content: &str,
) -> Result<chat_questions::Question, String> {
    let question = core.with_store(|store| {
        store.answer_chat_question(conversation_id, question_id, content)
    })?;
    if question.mode == "deferred" {
        let store = core.store.clone();
        let codex = Arc::clone(&core.codex);
        let hermes = Arc::clone(&core.hermes);
        let dsh = Arc::clone(&core.dsh);
        let claude = Arc::clone(&core.claude);
        let opencode = Arc::clone(&core.opencode);
        let antigravity = Arc::clone(&core.antigravity);
        let queued = question.clone();
        std::thread::spawn(move || {
            loop {
                let ready = {
                    let store = store.lock().unwrap();
                    let Ok(rows) = store.chat_questions(&queued.conversation_id) else {
                        return;
                    };
                    if !rows.iter().any(|row| {
                        row.id == queued.id && row.status == "answered" && row.delivery == "queued"
                    }) {
                        return;
                    }
                    store
                        .connection
                        .query_row(
                            "SELECT NOT EXISTS(SELECT 1 FROM runs WHERE agent_id=?1 AND status IN ('starting','running','cancelling'))",
                            [&queued.agent_id],
                            |row| row.get::<_, bool>(0),
                        )
                        .unwrap_or(false)
                };
                if ready {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let message = queued.answer_message_id.as_deref().unwrap_or_default();
            let reply = format!(
                "对你刚才的问题“{}”，我的回答是：{}。请按这个实际回答继续，保留已完成工作。",
                queued.prompt,
                queued.answer.as_deref().unwrap_or_default()
            );
            let result = match queued.agent_id.as_str() {
                "codex-win" => codex.send(&queued.conversation_id, message, &reply).map(|_| ()),
                "hermes-win" => hermes.send(&queued.conversation_id, message, &reply).map(|_| ()),
                "dsh-win" => dsh.send(&queued.conversation_id, message, &reply).map(|_| ()),
                "claude-win" => claude.send(&queued.conversation_id, message, &reply).map(|_| ()),
                "opencode-win" => opencode.send(&queued.conversation_id, message, &reply).map(|_| ()),
                "antigravity-win" => antigravity.send(&queued.conversation_id, message, &reply).map(|_| ()),
                _ => Err("提问成员不可用".into()),
            };
            let store = store.lock().unwrap();
            match result {
                Ok(()) => {
                    let _ = store.connection.execute(
                        "UPDATE chat_questions SET delivery='sent' WHERE id=?1",
                        [&queued.id],
                    );
                }
                Err(_) => {
                    let _ = store.connection.execute(
                        "UPDATE chat_questions SET status='pending',delivery='awaiting',error='回答未能送达，请连接成员或等待当前任务完成后重试' WHERE id=?1 AND delivery='queued'",
                        [&queued.id],
                    );
                }
            }
        });
    }
    Ok(question)
}

fn dispatch_answer_chat_question(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AnswerChatQuestionArgs = parse_args(args)?;
    to_json(answer_chat_question(
        core,
        &a.conversation_id,
        &a.question_id,
        &a.content,
    ))
}

pub fn project_inquiries(
    core: &Core,
    conversation_id: &str,
) -> Result<Vec<crate::project_inquiries::Inquiry>, String> {
    core.with_store(|store| store.project_inquiries(conversation_id))
}

fn dispatch_project_inquiries(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(project_inquiries(core, &a.conversation_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerProjectInquiryArgs {
    conversation_id: String,
    inquiry_id: String,
    answer: String,
}

pub fn answer_project_inquiry(
    core: &Core,
    conversation_id: &str,
    inquiry_id: &str,
    answer: &str,
) -> Result<crate::project_inquiries::Inquiry, String> {
    core.with_store(|store| store.answer_inquiry(conversation_id, inquiry_id, answer))
}

fn dispatch_answer_project_inquiry(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AnswerProjectInquiryArgs = parse_args(args)?;
    to_json(answer_project_inquiry(
        core,
        &a.conversation_id,
        &a.inquiry_id,
        &a.answer,
    ))
}

// ── 主脑派活与待机状态 ──

pub fn brain_live_jobs(core: &Core, conversation_id: &str) -> Result<i64, String> {
    core.with_store(|store| store.brain_live_jobs(conversation_id))
}

fn dispatch_brain_live_jobs(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(brain_live_jobs(core, &a.conversation_id))
}

pub fn brain_overview(
    core: &Core,
    conversation_id: &str,
) -> Result<project_brain::BrainOverview, String> {
    core.with_store(|store| store.brain_overview(conversation_id))
}

fn dispatch_brain_overview(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ConversationIdArgs = parse_args(args)?;
    to_json(brain_overview(core, &a.conversation_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopBrainJobArgs {
    conversation_id: String,
    job_id: String,
}

pub fn stop_brain_job(core: &Core, conversation_id: &str, job_id: &str) -> Result<(), String> {
    core.with_store(|store| store.stop_brain_job(conversation_id, job_id))?;
    core.events.emit("brain-state", conversation_id);
    Ok(())
}

fn dispatch_stop_brain_job(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: StopBrainJobArgs = parse_args(args)?;
    to_json(stop_brain_job(core, &a.conversation_id, &a.job_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelProjectRequestArgs {
    conversation_id: String,
    request_id: String,
}

pub fn cancel_project_request(
    core: &Core,
    conversation_id: &str,
    request_id: &str,
) -> Result<(), String> {
    core.with_store(|store| {
        project_requests::cancel_by_user(&store.connection, conversation_id, request_id)
    })?;
    core.events.emit("brain-state", conversation_id);
    Ok(())
}

fn dispatch_cancel_project_request(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: CancelProjectRequestArgs = parse_args(args)?;
    to_json(cancel_project_request(
        core,
        &a.conversation_id,
        &a.request_id,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveBrainItemsArgs {
    conversation_id: String,
    kind: String,
    ids: Vec<String>,
}

pub fn remove_brain_items(
    core: &Core,
    conversation_id: &str,
    kind: &str,
    ids: &[String],
) -> Result<(), String> {
    core.with_store(|store| store.remove_brain_items(conversation_id, kind, ids))?;
    core.events.emit("brain-state", conversation_id);
    Ok(())
}

fn dispatch_remove_brain_items(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: RemoveBrainItemsArgs = parse_args(args)?;
    to_json(remove_brain_items(core, &a.conversation_id, &a.kind, &a.ids))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrainWatchActionArgs {
    conversation_id: String,
    watch_id: String,
    action: String,
}

pub fn brain_watch_action(
    core: &Core,
    conversation_id: &str,
    watch_id: &str,
    action: &str,
) -> Result<(), String> {
    core.with_store(|store| brain_watch::user_action(&store.connection, conversation_id, watch_id, action))?;
    core.events.emit("brain-state", conversation_id);
    Ok(())
}

fn dispatch_brain_watch_action(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: BrainWatchActionArgs = parse_args(args)?;
    to_json(brain_watch_action(
        core,
        &a.conversation_id,
        &a.watch_id,
        &a.action,
    ))
}

// ── 原生客户端 / 原生历史会话接入 ──

pub fn open_agent_client(agent_id: &str) -> Result<String, String> {
    clients::open(agent_id)
}

fn dispatch_open_agent_client(_core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AgentIdArgs = parse_args(args)?;
    to_json(open_agent_client(&a.agent_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeSessionsArgs {
    agent_id: String,
    #[serde(default)]
    conversation_id: Option<String>,
}

pub fn native_sessions(
    core: &Core,
    agent_id: &str,
    conversation_id: Option<&str>,
) -> Result<Vec<codex::NativeSession>, String> {
    let mut sessions = match agent_id {
        "codex-win" => core.codex.list_sessions()?,
        "dsh-win" => core.dsh.list_sessions()?,
        "claude-win" => core.claude.list_sessions()?,
        "hermes-win" => core.hermes.list_sessions()?,
        "opencode-win" => core.opencode.list_sessions()?,
        // 桥不列 agy 的历史对话（存在 agy 自己的 .db 里，没有公开格式）。
        "antigravity-win" => Vec::new(),
        "albion-wsl" => core.albion.list_sessions()?,
        _ => return Err("成员不存在".into()),
    };
    // 标出占用情况与当前绑定，界面据此决定能不能点「接入」。
    core.with_store(|store| {
        let owners = store.native_session_owners(agent_id)?;
        let bound = conversation_id
            .and_then(|id| store.detail(id).ok())
            .and_then(|detail| {
                detail
                    .sessions
                    .into_iter()
                    .find(|session| session.agent_id == agent_id)
            })
            .and_then(|session| session.native_session_id);
        for session in &mut sessions {
            session.occupied_by = owners.get(&session.id).cloned();
            session.current = bound.as_deref() == Some(session.id.as_str());
        }
        Ok(sessions)
    })
}

fn dispatch_native_sessions(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: NativeSessionsArgs = parse_args(args)?;
    to_json(native_sessions(
        core,
        &a.agent_id,
        a.conversation_id.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachNativeSessionArgs {
    conversation_id: String,
    agent_id: String,
    native_session_id: String,
    #[serde(default)]
    native_cwd: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

pub fn attach_native_session(
    core: &Core,
    conversation_id: &str,
    agent_id: &str,
    native_session_id: &str,
    native_cwd: Option<&str>,
    title: Option<&str>,
) -> Result<ConversationDetail, String> {
    core.with_store(|store| {
        store.attach_native_session(conversation_id, agent_id, native_session_id, native_cwd)?;
        // 接入后沿用原生会话原本的名称（去掉换行、截到 80 字）；名称不可用时保留原名。
        if let Some(title) = title {
            let title: String = title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            if !title.is_empty() {
                store.rename(conversation_id, &title)?;
            }
        }
        store.detail(conversation_id)
    })
}

fn dispatch_attach_native_session(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: AttachNativeSessionArgs = parse_args(args)?;
    to_json(attach_native_session(
        core,
        &a.conversation_id,
        &a.agent_id,
        &a.native_session_id,
        a.native_cwd.as_deref(),
        a.title.as_deref(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{dispatch, meta, Caller};
    use crate::events::EventBus;
    use crate::shell::NoopShell;
    use std::collections::HashSet;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tongxi-cmd-chat-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn entries_count_permissions_and_limits_match() {
        assert_eq!(ENTRIES.len(), 31);
        let mut seen = HashSet::new();
        for item in ENTRIES {
            assert!(seen.insert(item.name), "duplicate entry {}", item.name);
        }

        // stage_attachment 必须为 48 MiB，其余均为 1 MiB
        assert_eq!(meta("stage_attachment").unwrap().max_body, MAX_LARGE_BODY);
        for item in ENTRIES {
            if item.name != "stage_attachment" {
                assert_eq!(item.max_body, MAX_BODY, "unexpected max_body on {}", item.name);
            }
        }

        // DesktopOnly 3 条
        for name in ["reveal_file", "paste_clipboard_files", "open_agent_client"] {
            let entry = meta(name).expect(name);
            assert_eq!(entry.access, Access::DesktopOnly, "{name}");
        }
        assert_eq!(meta("reveal_file").unwrap().exec, ExecMode::Fast);
        assert_eq!(meta("paste_clipboard_files").unwrap().exec, ExecMode::Fast);
        assert_eq!(meta("open_agent_client").unwrap().exec, ExecMode::Blocking);

        // Blocking Read 4 条
        for name in [
            "project_inquiries",
            "brain_live_jobs",
            "brain_overview",
            "native_sessions",
        ] {
            let entry = meta(name).expect(name);
            assert_eq!(entry.access, Access::Read, "{name}");
            assert_eq!(entry.exec, ExecMode::Blocking, "{name}");
        }
    }

    #[test]
    fn args_deserialization_and_gateway_desktop_only_guards() {
        let dir = temp_dir("dispatch");
        let core = Core::boot(dir.clone(), EventBus::new(), Arc::new(NoopShell)).unwrap();

        for name in ["reveal_file", "paste_clipboard_files", "open_agent_client"] {
            let err = dispatch(&core, Caller::RemoteGateway, name, Value::Null).unwrap_err();
            assert!(matches!(err, DispatchError::Forbidden), "{name}: {err:?}");
        }

        // list_agents / pending_chat_questions 支持无参（null）
        let agents = dispatch(&core, Caller::RemoteGateway, "list_agents", Value::Null).unwrap();
        assert!(!agents.as_array().unwrap().is_empty());
        let pending =
            dispatch(&core, Caller::RemoteGateway, "pending_chat_questions", Value::Null).unwrap();
        assert_eq!(pending, serde_json::json!([]));

        // camelCase + Option#[serde(default)] 校验
        let native_args: NativeSessionsArgs =
            parse_args(serde_json::json!({"agentId": "codex-win"})).unwrap();
        assert_eq!(native_args.agent_id, "codex-win");
        assert_eq!(native_args.conversation_id, None);

        let attach_args: AttachNativeSessionArgs = parse_args(serde_json::json!({
            "conversationId": "c1",
            "agentId": "codex-win",
            "nativeSessionId": "s1"
        }))
        .unwrap();
        assert_eq!(attach_args.native_cwd, None);
        assert_eq!(attach_args.title, None);

        // antigravity native_sessions 走空列表 + DB 绑定查询
        let agy_sessions = dispatch(
            &core,
            Caller::RemoteGateway,
            "native_sessions",
            serde_json::json!({"agentId": "antigravity-win"}),
        )
        .unwrap();
        assert_eq!(agy_sessions, serde_json::json!([]));

        // 创建群聊、改名、归档（经过 Core::guard_all）
        let created = dispatch(
            &core,
            Caller::RemoteGateway,
            "create_conversation",
            serde_json::json!({"title": "测试群", "kind": "group", "members": ["codex-win"]}),
        )
        .unwrap();
        let conv_id = created["id"].as_str().unwrap().to_owned();
        let renamed = dispatch(
            &core,
            Caller::RemoteGateway,
            "rename_conversation",
            serde_json::json!({"id": conv_id, "title": "新标题"}),
        )
        .unwrap();
        assert_eq!(renamed["title"], "新标题");
        let archived = dispatch(
            &core,
            Caller::RemoteGateway,
            "archive_conversation",
            serde_json::json!({"id": conv_id, "archived": true}),
        )
        .unwrap();
        assert_eq!(archived["archived"], true);

        core.shutdown();
        core.courier.join_threads();
        let _ = std::fs::remove_dir_all(dir);
    }
}
