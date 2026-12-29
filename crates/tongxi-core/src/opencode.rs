//! OpenCode 成员：它自带标准 ACP（`opencode acp`），直接用通用的 ACP 运行时（hermes.rs），不另写桥。

pub const AGENT_ID: &str = "opencode-win";

/// 配置里给 build 定的思考强度（magpie 也写在这里）记成那个模型的默认：ACP 会话不认 `agent.build.variant`，要同席自己发。
pub(crate) fn apply_configured_effort(models: &mut [crate::models::ModelOption]) {
    // shortcut: 只读全局 opencode.json，带注释的 jsonc 和项目级配置读不到（按没设处理）；有人这么配时改读 `opencode debug config`
    let Some(path) = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("USERPROFILE")?).join(".config")))
        .map(|root| root.join("opencode/opencode.json"))
    else {
        return;
    };
    let config = std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    mark_default(&config, models);
}

fn mark_default(config: &serde_json::Value, models: &mut [crate::models::ModelOption]) {
    let build = &config["agent"]["build"];
    let (Some(model), Some(effort)) = (build["model"].as_str().or(config["model"].as_str()), build["variant"].as_str()) else {
        return;
    };
    if let Some(entry) = models.iter_mut().find(|entry| entry.id == model && entry.efforts.iter().any(|level| level == effort)) {
        entry.default_effort = Some(effort.into());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn configured_variant_becomes_the_default_of_its_model_only() {
        let models = || {
            crate::dsh::models_from_response(&json!({"configOptions":[
                {"id":"model","currentValue":"magpie/neon","options":[{"value":"magpie/neon"},{"value":"opencode/big-pickle"}]},
                {"id":"effort","category":"thought_level","currentValue":"low","options":[{"value":"low"},{"value":"high"},{"value":"default"}]}
            ]}))
        };
        let mut found = models();
        super::mark_default(&json!({"model":"magpie/neon","agent":{"build":{"variant":"high"}}}), &mut found);
        assert_eq!(found[0].default_effort.as_deref(), Some("high"));
        assert_eq!(found[1].default_effort, None);
        let mut unsupported = models();
        super::mark_default(&json!({"model":"magpie/neon","agent":{"build":{"variant":"ultra"}}}), &mut unsupported);
        assert_eq!(unsupported[0].default_effort, None);
        super::mark_default(&serde_json::Value::Null, &mut unsupported);
        assert_eq!(unsupported[0].default_effort, None);
    }
}
