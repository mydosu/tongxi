//! 服务巡检/更新/回滚与独立封装成员运行时命令（S4b 主阵地）。

use super::{parse_args, to_json, Access, CommandEntry, DispatchError, EmptyArgs, ExecMode, MAX_BODY};
use crate::codex::RuntimeSnapshot;
use crate::core::Core;
use crate::services::{self, ServiceInfo};
use serde::Deserialize;
use serde_json::Value;

pub const ENTRIES: &[CommandEntry] = &[
    CommandEntry {
        name: "service_inventory",
        access: Access::Read,
        exec: ExecMode::Fast,
        max_body: MAX_BODY,
        handler: dispatch_service_inventory,
    },
    CommandEntry {
        name: "restart_service",
        access: Access::Write,
        exec: ExecMode::Blocking,
        max_body: MAX_BODY,
        handler: dispatch_restart_service,
    },
];

pub fn service_inventory(core: &Core) -> Vec<ServiceInfo> {
    services::inventory(core)
}

fn dispatch_service_inventory(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let _: EmptyArgs = parse_args(args)?;
    to_json(Ok(service_inventory(core)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceIdArgs {
    service_id: String,
}

pub fn restart_service(core: &Core, service_id: &str) -> Result<RuntimeSnapshot, String> {
    services::restart_blocking(core, service_id, None)
}

fn dispatch_restart_service(core: &Core, args: Value) -> Result<Value, DispatchError> {
    let a: ServiceIdArgs = parse_args(args)?;
    to_json(restart_service(core, &a.service_id))
}
