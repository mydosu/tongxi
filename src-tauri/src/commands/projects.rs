//! 项目管理、席位与群聊讨论相关命令（S4a 主阵地）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY};
use crate::core::Core;
use crate::project_store::Project;
use serde_json::Value;

pub const ENTRIES: &[CommandEntry] = &[CommandEntry {
    name: "list_projects",
    access: Access::Read,
    exec: ExecMode::Fast,
    max_body: MAX_BODY,
    handler: dispatch_list_projects,
}];

pub fn list_projects(core: &Core) -> Result<Vec<Project>, String> {
    core.with_store(|store| store.projects())
}

fn dispatch_list_projects(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(list_projects(core))
}
