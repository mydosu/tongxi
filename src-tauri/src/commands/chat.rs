//! 会话、消息、附件、提问与派活相关命令（S4d 主阵地）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, ExecMode, MAX_BODY};
use crate::core::Core;
use crate::store::Conversation;
use serde::Deserialize;
use serde_json::Value;

pub const ENTRIES: &[CommandEntry] = &[
    CommandEntry {
        name: "list_conversations",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_list_conversations,
    },
    CommandEntry {
        name: "stop_brain_job",
        access: Access::Write,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_stop_brain_job,
    },
];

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
