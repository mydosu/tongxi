//! 成员面板 / 项目设置抽屉：src/project_settings.ts + src/seats.ts + src/model_select.ts + src/main.ts (fillMembersPanel) 的 GPUI 一比一迁移。
//! 样式遵循 d2ae647 桌面扁平化规则：
//! - 抽屉无阴影（box-shadow: none），1px 细线边框，毛玻璃淡底；
//! - 内部分组淡白无描边无影；输入框/下拉框/长期授权 textarea 45% 白底 + 细线 + 无影，聚焦换按钮色边；
//! - 面板内次按钮常态透明无边，悬停为按钮色 14% 淡底 + 按钮色字。

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use gpui_kit::{
    component::input::{Input, InputEvent, InputState, Textarea, TextareaState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;

use crate::{
    harness_key,
    inquiries::ld,
    motion::OverlayKind,
    native_sessions::{
        default_coordinator, format_session_when, is_brain, is_seat, normalize_session_title,
        short_session_id, PROJECT_AGENTS,
    },
    snapshot::base_agent,
    transport::{invoke, supports_desktop_only},
    types::{
        BindingChoice, ConversationDetail, ModelOption, NativeSession, RoleChoice, RuntimeSnapshot,
        SessionBinding,
    },
    ui::{self, icon, primary_button, ACCENT2, INK, LINE},
    Hub, Screen,
};

pub fn clamp_chars(s: &str, max: usize) -> Option<String> {
    if s.chars().count() > max {
        Some(s.chars().take(max).collect())
    } else {
        None
    }
}

pub fn should_disable_project_roster(
    discussions_latest: Option<&crate::types::Discussion>,
    live_brain_jobs: &HashMap<String, usize>,
    group_id: &str,
) -> bool {
    let disc_busy = discussions_latest
        .is_some_and(|d| d.conversation_id == group_id && crate::dialogs::discussion_busy(Some(d)));
    let job_busy = live_brain_jobs.get(group_id).copied().unwrap_or(0) > 0;
    disc_busy || job_busy
}

pub fn effort_label(value: &str) -> &str {
    match value {
        "none" | "off" => "关闭",
        "minimal" => "最少",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "很高",
        "max" => "最大",
        "ultra" => "Ultra",
        other => other,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelProvider {
    pub id: String,
    pub name: String,
    pub models: Vec<String>,
}

fn provider_label(id: &str) -> String {
    if id == "__default__" {
        return "默认提供商".into();
    }
    id.replace(['_', '-'], " ")
        .split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn model_providers(models: &[ModelOption]) -> Vec<ModelProvider> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, ModelProvider> = HashMap::new();
    for m in models {
        let pid = m
            .provider_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("__default__")
            .to_string();
        if !map.contains_key(&pid) {
            order.push(pid.clone());
            map.insert(
                pid.clone(),
                ModelProvider {
                    id: pid.clone(),
                    name: m
                        .provider_name
                        .clone()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| provider_label(&pid)),
                    models: Vec::new(),
                },
            );
        }
        let g = map.get_mut(&pid).unwrap();
        if let Some(pn) = m.provider_name.as_deref().filter(|s| !s.is_empty()) {
            g.name = pn.to_string();
        }
        g.models.push(m.id.clone());
    }
    order.into_iter().filter_map(|id| map.remove(&id)).collect()
}

pub fn selected_provider(models: &[ModelOption], model_id: Option<&str>) -> String {
    if let Some(mid) = model_id {
        if let Some(found) = models.iter().find(|m| m.id == mid) {
            if let Some(pid) = found.provider_id.as_deref().filter(|s| !s.is_empty()) {
                return pid.to_string();
            }
        }
    }
    model_providers(models)
        .first()
        .map(|p| p.id.clone())
        .unwrap_or_else(|| "__default__".into())
}

/// 计算项目成员勾选框相对当前成员的变化：
/// - 若无增减返回 `Ok(None)`；
/// - 若全部取消勾选返回 `Err("项目至少需要一位成员")`；
/// - 否则按 `PROJECT_AGENTS` 顺序拼接保留的非项目成员并返回 `Ok(Some(next_members))`。
pub fn compute_project_roster_change(
    current_members: &[String],
    roster_checked: &HashSet<String>,
) -> Result<Option<Vec<String>>, String> {
    let chosen: Vec<String> = PROJECT_AGENTS
        .iter()
        .filter(|id| roster_checked.contains(**id))
        .map(|id| (*id).to_string())
        .collect();
    if chosen.is_empty() {
        return Err("项目至少需要一位成员".into());
    }
    let current_project: HashSet<&str> = current_members
        .iter()
        .map(String::as_str)
        .filter(|id| PROJECT_AGENTS.contains(id))
        .collect();
    if chosen.len() == current_project.len()
        && chosen.iter().all(|id| current_project.contains(id.as_str()))
    {
        return Ok(None);
    }
    let mut next_members = chosen;
    next_members.extend(
        current_members
            .iter()
            .filter(|id| !PROJECT_AGENTS.contains(&id.as_str()))
            .cloned(),
    );
    Ok(Some(next_members))
}

pub fn parse_spend_caps(entries: &[(String, String)]) -> Result<BTreeMap<String, f64>, String> {
    let mut out = BTreeMap::new();
    for (agent_id, raw) in entries {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: f64 = trimmed
            .parse()
            .map_err(|_| format!("{agent_id} 的每日花费上限格式无效"))?;
        if !val.is_finite() || val < 0.01 {
            return Err("每日花费上限需大于等于 0.01 美元".into());
        }
        out.insert(agent_id.clone(), val);
    }
    Ok(out)
}

pub fn diff_session_bindings(
    original: &[SessionBinding],
    draft: &HashMap<String, Option<String>>,
    native_lists: &HashMap<String, Vec<NativeSession>>,
) -> Vec<BindingChoice> {
    let mut out = Vec::new();
    for b in original {
        if b.busy {
            continue;
        }
        let next = draft
            .get(&b.agent_id)
            .cloned()
            .unwrap_or_else(|| b.native_session_id.clone());
        if next == b.native_session_id {
            continue;
        }
        let cwd = next.as_ref().and_then(|nid| {
            let base = base_agent(&b.agent_id);
            native_lists
                .get(base)
                .and_then(|list| list.iter().find(|s| &s.id == nid))
                .and_then(|s| s.cwd.clone())
        });
        out.push(BindingChoice {
            agent_id: b.agent_id.clone(),
            target: "member".into(),
            native_session_id: next,
            native_cwd: cwd,
        });
    }
    out
}

/// 成员面板次按钮样式（d2ae647 / theme.css:1141-1149）：常态透明无边，悬停按钮色 14% 淡底 + 按钮色文字。
pub(crate) fn panel_secondary_button(
    id: impl Into<ElementId>,
    btn: Hsla,
    label: impl Into<SharedString>,
    disabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(30.))
        .px(px(10.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .bg(transparent_black())
        .text_size(px(12.))
        .text_color(rgb(0x5d6788))
        .when(disabled, |d| d.opacity(0.45))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(move |d| d.bg(btn.opacity(0.14)).text_color(btn))
        })
        .child(label.into())
}

/// 扁平分组卡（d2ae647 / theme.css:1032-1033）：30% 白底、无描边、无投影。
fn panel_fieldset() -> Div {
    div()
        .p(px(12.))
        .rounded(px(12.))
        .bg(rgba(0xffffff4d))
        .flex()
        .flex_col()
        .gap(px(8.))
}

/// 扁平输入框/下拉触发器（d2ae647 / 06995ea）：45% 白底、细线边框、无投影。
fn flat_dropdown_trigger(id: impl Into<ElementId>, focused: bool, btn: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(10.))
        .rounded(px(8.))
        .bg(rgba(0xffffff73))
        .border_1()
        .border_color(if focused { btn.into() } else { rgba(LINE) })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(rgba(INK))
        .cursor_pointer()
}

#[derive(Clone, Debug)]
pub struct SeatDraft {
    pub seat_id: String,
    pub chat_id: String,
    pub base_agent: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub rename_input: Entity<InputState>,
    pub last_saved_label: String,
    pub _subs: Arc<Vec<Subscription>>,
}

pub struct ProjectPanelDraft {
    pub coordinator: RoleChoice,
    pub coordinator_provider: String,
    pub leader_input: Entity<InputState>,
    pub leader_synced: String,
    pub _leader_subs: Vec<Subscription>,
    pub seats: Vec<SeatDraft>,
    pub bindings: Vec<SessionBinding>,
    pub binding_draft: HashMap<String, Option<String>>,
    pub roster_checked: HashSet<String>,
    pub new_seat_agent: String,
    pub new_seat_label: Entity<InputState>,
    pub permission_tier: String,
    pub grants_input: Entity<TextareaState>,
    pub spend_cap_inputs: Vec<(String, Entity<InputState>)>,
    pub project_accept: String,
    pub open_dropdown: Option<String>,
    pub _extra_subs: Vec<Subscription>,
}

pub struct MemberPanelState {
    pub open: bool,
    pub conversation_id: String,
    pub detail: Option<ConversationDetail>,
    pub loading: bool,
    pub saving: bool,
    pub error: String,
    pub scroll: ScrollHandle,
    /// 保持折叠节展开状态（project_settings.ts openSections）。
    pub open_sections: HashSet<String>,
    /// 项目群表单草稿。
    pub project_draft: Option<ProjectPanelDraft>,
    /// 普通群成员勾选。
    pub group_members: HashSet<String>,
    /// 私聊工作目录输入。
    pub cwd_input: Option<Entity<InputState>>,
    pub cwd_conv_id: String,
    pub cwd_hint: String,
    pub _cwd_subs: Vec<Subscription>,
    pub picking_folder: bool,
}

impl Default for MemberPanelState {
    fn default() -> Self {
        Self {
            open: false,
            conversation_id: String::new(),
            detail: None,
            loading: false,
            saving: false,
            error: String::new(),
            scroll: ScrollHandle::new(),
            open_sections: HashSet::new(),
            project_draft: None,
            group_members: HashSet::new(),
            cwd_input: None,
            cwd_conv_id: String::new(),
            cwd_hint: String::new(),
            _cwd_subs: Vec::new(),
            picking_folder: false,
        }
    }
}

impl Hub {
    /// 暴露给页头 / 对话页调用：打开右侧成员面板 / 项目设置抽屉。
    pub fn open_member_panel(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        self.member_panel.open = true;
        self.member_panel.conversation_id = group_id.clone();
        self.member_panel.error.clear();
        self.member_panel.cwd_hint.clear();
        self.member_panel.loading = true;
        // G-052：对齐 fillMembersPanel，重开同会话时重新拉取内联原生会话列表。
        self.native_sessions.inline_conv.clear();
        if let Some(d) = self.detail.as_ref().filter(|d| d.conversation.id == group_id).cloned() {
            self.apply_member_panel_detail(d, Vec::new(), window, cx);
        }
        cx.notify();
        self.reload_member_panel(group_id, window, cx);
    }

    pub fn toggle_member_panel(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.member_panel.open && self.member_panel.conversation_id == group_id {
            self.close_member_panel(cx);
        } else {
            self.open_member_panel(group_id, window, cx);
        }
    }

    pub fn close_member_panel(&mut self, cx: &mut Context<Self>) {
        if !self.member_panel.open {
            return;
        }
        self.member_panel.open = false;
        self.motion.close_overlay("member-panel");
        if let Some(p) = self.member_panel.project_draft.as_mut() {
            p.open_dropdown = None;
        }
        cx.notify();
    }

    pub fn sync_member_panel_bindings(
        &mut self,
        group_id: String,
        bindings: Vec<SessionBinding>,
    ) {
        if self.member_panel.conversation_id != group_id {
            return;
        }
        if let Some(p) = self.member_panel.project_draft.as_mut() {
            for b in &bindings {
                p.binding_draft
                    .insert(b.agent_id.clone(), b.native_session_id.clone());
            }
            p.bindings = bindings;
        }
    }

    fn reload_member_panel(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.member_panel.loading = true;
        let detail_task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": group_id }));
        let bindings_task = invoke::<Vec<SessionBinding>>(
            cx,
            "project_session_bindings",
            json!({ "conversationId": group_id }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let detail_res = detail_task.await;
            let bindings = match &detail_res {
                Ok(d) if d.project.is_some() => bindings_task.await.unwrap_or_default(),
                _ => Vec::new(),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.member_panel.conversation_id != group_id {
                    return;
                }
                this.member_panel.loading = false;
                match detail_res {
                    Ok(d) => {
                        this.apply_member_panel_detail(d, bindings, window, cx);
                    }
                    Err(e) => {
                        this.member_panel.error = ui::relabel(&e, &this.leader);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_member_panel_detail(
        &mut self,
        detail: ConversationDetail,
        bindings: Vec<SessionBinding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conv_id = detail.conversation.id.clone();
        if detail.project.is_some() {
            self.rooms_by_group
                .insert(conv_id.clone(), detail.project_agent_chats.clone());
            // 拉取各席位对应底层成员的原生会话列表与详细信息
            let non_brain_chats: Vec<_> = detail
                .project_agent_chats
                .iter()
                .filter(|c| !is_brain(&c.agent_id))
                .cloned()
                .collect();

            let mut seat_chats: HashMap<String, ConversationDetail> = HashMap::new();
            let chat_tasks: Vec<_> = non_brain_chats
                .iter()
                .map(|c| {
                    (
                        c.agent_id.clone(),
                        invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": c.conversation_id })),
                    )
                })
                .collect();

            // 先用当前已有数据建草稿，异步再补齐每个席位自己的会话 model/effort。
            let mut ids: Vec<String> = Vec::new();
            for c in &non_brain_chats {
                let base = base_agent(&c.agent_id).to_string();
                if !ids.contains(&base) {
                    ids.push(base);
                }
            }
            if ids.is_empty() {
                for m in &detail.conversation.members {
                    if PROJECT_AGENTS.contains(&m.as_str()) && !ids.contains(m) {
                        ids.push(m.clone());
                    }
                }
            }
            for base in &ids {
                self.load_native_sessions_for(base.clone(), None, false, cx);
            }

            let coord_agent = detail
                .project_coordinator
                .as_ref()
                .map(|c| c.agent.clone())
                .filter(|a| ids.contains(a))
                .unwrap_or_else(|| default_coordinator(&ids, None));
            let coord = RoleChoice {
                agent: coord_agent.clone(),
                model: detail.project_coordinator.as_ref().and_then(|c| c.model.clone()),
                effort: detail.project_coordinator.as_ref().and_then(|c| c.effort.clone()),
            };
            let coord_models = self
                .runtimes
                .get(&coord.agent)
                .map(|r| r.models.clone())
                .unwrap_or_default();
            let coord_provider = selected_provider(&coord_models, coord.model.as_deref());

            let leader_val = self.leader.clone();
            let leader_input = cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder("Leader");
                s.set_value(leader_val.clone(), window, cx);
                s
            });
            let leader_subs = vec![
                cx.subscribe_in(&leader_input, window, |this, inp, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => {
                            let val = inp.read(cx).value().to_string();
                            if let Some(clamped) = clamp_chars(&val, 20) {
                                inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                            }
                        }
                        InputEvent::PressEnter { .. } | InputEvent::Blur => {
                            this.save_leader_name_from_panel(window, cx);
                        }
                        _ => {}
                    }
                }),
            ];

            let grants_text = detail.project_grants.clone();
            let grants_input = cx.new(|cx| {
                let mut t = TextareaState::new(window, cx)
                    .placeholder("例如：允许提交并推送 main（不 force push、不改写历史）；允许部署到 WSL 生产脑，部署前先备份");
                t.set_value(grants_text, window, cx);
                t
            });

            let new_seat_label = cx.new(|cx| {
                InputState::new(window, cx).placeholder("新会话的名字（可选，如：快手、审稿）")
            });
            let extra_subs = vec![
                cx.subscribe_in(&grants_input, window, |_, inp, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let val = inp.read(cx).value().to_string();
                        if let Some(clamped) = clamp_chars(&val, 500) {
                            inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                        }
                    }
                }),
                cx.subscribe_in(&new_seat_label, window, |_, inp, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let val = inp.read(cx).value().to_string();
                        if let Some(clamped) = clamp_chars(&val, 20) {
                            inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                        }
                    }
                }),
            ];

            let spend_cap_inputs = ids
                .iter()
                .map(|id| {
                    let existing = detail
                        .spend_cap
                        .get(id)
                        .map(|v| format!("{v}"))
                        .unwrap_or_default();
                    let inp = cx.new(|cx| {
                        let mut s = InputState::new(window, cx).placeholder("不限");
                        s.set_value(existing, window, cx);
                        s
                    });
                    (id.clone(), inp)
                })
                .collect();

            let mut seats = Vec::new();
            for c in &non_brain_chats {
                let base = base_agent(&c.agent_id).to_string();
                let runtime = self.runtimes.get(&base);
                let default_m = runtime.and_then(|r| r.default_model.clone()).unwrap_or_default();
                let models = runtime.map(|r| r.models.clone()).unwrap_or_default();
                let provider = selected_provider(&models, Some(&default_m));
                let saved_label = c.label.clone().unwrap_or_default();
                let placeholder = self.global_name(&c.agent_id);
                let seat_id = c.agent_id.clone();
                let gid = conv_id.clone();
                let rename_input = cx.new(|cx| {
                    let mut s = InputState::new(window, cx).placeholder(placeholder);
                    s.set_value(saved_label.clone(), window, cx);
                    s
                });
                let sid_enter = seat_id.clone();
                let gid_enter = gid.clone();
                let subs = Arc::new(vec![cx.subscribe_in(
                    &rename_input,
                    window,
                    move |this, inp, event: &InputEvent, window, cx| {
                        match event {
                            InputEvent::Change => {
                                let val = inp.read(cx).value().to_string();
                                if let Some(clamped) = clamp_chars(&val, 20) {
                                    inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                                }
                            }
                            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                                this.rename_project_seat_cmd(gid_enter.clone(), sid_enter.clone(), window, cx);
                            }
                            _ => {}
                        }
                    },
                )]);
                seats.push(SeatDraft {
                    seat_id,
                    chat_id: c.conversation_id.clone(),
                    base_agent: base,
                    provider,
                    model: default_m,
                    effort: String::new(),
                    rename_input,
                    last_saved_label: saved_label,
                    _subs: subs,
                });
            }

            let mut binding_draft = HashMap::new();
            for b in &bindings {
                binding_draft.insert(b.agent_id.clone(), b.native_session_id.clone());
            }

            let roster_checked: HashSet<String> = detail
                .conversation
                .members
                .iter()
                .filter(|id| PROJECT_AGENTS.contains(&id.as_str()))
                .cloned()
                .collect();

            self.member_panel.project_draft = Some(ProjectPanelDraft {
                coordinator: coord,
                coordinator_provider: coord_provider,
                leader_input,
                leader_synced: leader_val,
                _leader_subs: leader_subs,
                seats,
                bindings,
                binding_draft,
                roster_checked,
                new_seat_agent: ids.first().cloned().unwrap_or_else(|| "codex-win".into()),
                new_seat_label,
                permission_tier: if detail.permission_tier.is_empty() {
                    "full".into()
                } else {
                    detail.permission_tier.clone()
                },
                grants_input,
                spend_cap_inputs,
                project_accept: if detail.project_accept.is_empty() {
                    "accept".into()
                } else {
                    detail.project_accept.clone()
                },
                open_dropdown: None,
                _extra_subs: extra_subs,
            });
            self.member_panel.detail = Some(detail);

            // 异步拉取每个席位专属会话的 model / reasoning_effort
            cx.spawn(async move |this, cx| {
                for (seat_id, t) in chat_tasks {
                    if let Ok(d) = t.await {
                        seat_chats.insert(seat_id, d);
                    }
                }
                let _ = this.update(cx, |this, cx| {
                    if this.member_panel.conversation_id != conv_id {
                        return;
                    }
                    let runtimes = this.runtimes.clone();
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        for seat in &mut p.seats {
                            if let Some(d) = seat_chats.get(&seat.seat_id) {
                                if let Some(s) = d.sessions.first() {
                                    let rt = runtimes.get(&seat.base_agent);
                                    let m = s
                                        .model
                                        .clone()
                                        .or_else(|| rt.and_then(|r| r.default_model.clone()))
                                        .unwrap_or_default();
                                    let models = rt.map(|r| r.models.clone()).unwrap_or_default();
                                    seat.provider = selected_provider(&models, Some(&m));
                                    seat.model = m;
                                    seat.effort = s.reasoning_effort.clone().unwrap_or_default();
                                }
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if detail.conversation.kind == "group" {
            self.member_panel.project_draft = None;
            self.member_panel.group_members = detail.conversation.members.iter().cloned().collect();
            self.member_panel.detail = Some(detail);
        } else {
            self.member_panel.project_draft = None;
            let cwd_val = detail
                .sessions
                .first()
                .and_then(|s| s.native_cwd.clone())
                .unwrap_or_default();
            if self.member_panel.cwd_conv_id != conv_id || self.member_panel.cwd_input.is_none() {
                let inp = cx.new(|cx| {
                    let mut s = InputState::new(window, cx).placeholder("未指定 · 用同席默认工作文件夹");
                    s.set_value(cwd_val, window, cx);
                    s
                });
                let sub = cx.subscribe_in(&inp, window, |this, inp, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        let raw = inp.read(cx).value().trim().to_string();
                        let next = if raw.is_empty() { None } else { Some(raw) };
                        this.save_session_cwd_cmd(next, window, cx);
                    }
                });
                self.member_panel.cwd_input = Some(inp);
                self.member_panel.cwd_conv_id = conv_id;
                self.member_panel._cwd_subs = vec![sub];
            } else if let Some(inp) = &self.member_panel.cwd_input {
                inp.update(cx, |s, cx| s.set_value(cwd_val, window, cx));
            }
            self.member_panel.detail = Some(detail);
        }
    }

    fn save_leader_name_from_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.member_panel.project_draft.as_ref() else { return };
        let next = p.leader_input.read(cx).value().trim().to_string();
        if next == p.leader_synced {
            return;
        }
        let gid = self.member_panel.conversation_id.clone();
        let task = invoke::<String>(cx, "leader_name", json!({ "name": next }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(saved) => {
                    this.leader = saved.clone();
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        p.leader_synced = saved.clone();
                        p.leader_input.update(cx, |s, cx| s.set_value(saved, window, cx));
                    }
                    this.refresh_list(false, window, cx);
                    if !gid.is_empty() {
                        this.reload_member_panel(gid.clone(), window, cx);
                        if this.selected.as_deref() == Some(&gid) && this.screen == Screen::Chat {
                            this.select_conversation(gid, window, cx);
                        }
                    }
                    cx.notify();
                }
                Err(e) => {
                    this.member_panel.error = ui::relabel(&e, &this.leader);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rename_project_seat_cmd(
        &mut self,
        group_id: String,
        seat_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.member_panel.project_draft.as_ref() else { return };
        let Some(seat) = p.seats.iter().find(|s| s.seat_id == seat_id) else { return };
        let label = seat.rename_input.read(cx).value().trim().to_string();
        if label == seat.last_saved_label {
            return;
        }
        let task = invoke::<String>(
            cx,
            "rename_project_seat",
            json!({ "conversationId": group_id, "seatId": seat_id, "label": label }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(saved_name) => {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        if let Some(seat) = p.seats.iter_mut().find(|s| s.seat_id == seat_id) {
                            seat.last_saved_label = label.clone();
                            seat.rename_input.update(cx, |s, cx| {
                                if label.is_empty() {
                                    s.set_placeholder(saved_name.clone(), window, cx);
                                }
                                s.set_value(label.clone(), window, cx);
                            });
                        }
                    }
                    if let Some(d) = this.detail.as_mut().filter(|d| d.conversation.id == group_id) {
                        for chat in &mut d.project_agent_chats {
                            if chat.agent_id == seat_id {
                                chat.name = saved_name.clone();
                                chat.label = if label.is_empty() { None } else { Some(label.clone()) };
                            }
                        }
                        this.rooms_by_group.insert(group_id.clone(), d.project_agent_chats.clone());
                    }
                    this.toast(format!("已改名为「{saved_name}」"), false, cx);
                    cx.notify();
                }
                Err(e) => {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        if let Some(seat) = p.seats.iter_mut().find(|s| s.seat_id == seat_id) {
                            let prev = seat.last_saved_label.clone();
                            seat.rename_input.update(cx, |s, cx| s.set_value(prev, window, cx));
                        }
                    }
                    this.member_panel.error = ui::relabel(&e, &this.leader);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_project_seat_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.member_panel.project_draft.as_ref() else { return };
        let gid = self.member_panel.conversation_id.clone();
        let agent_id = p.new_seat_agent.clone();
        let raw_label = p.new_seat_label.read(cx).value().trim().to_string();
        let label = if raw_label.is_empty() { None } else { Some(raw_label) };
        self.member_panel.saving = true;
        self.member_panel.error.clear();
        cx.notify();

        let task = invoke::<String>(
            cx,
            "add_project_seat",
            json!({ "conversationId": gid, "agentId": agent_id, "label": label }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.saving = false;
                match res {
                    Ok(_) => {
                        this.refresh_list(false, window, cx);
                        this.reload_member_panel(gid.clone(), window, cx);
                        if this.selected.as_deref() == Some(&gid) && this.screen == Screen::Chat {
                            this.select_conversation(gid, window, cx);
                        }
                        this.toast("已新开一个成员会话", false, cx);
                    }
                    Err(e) => this.member_panel.error = ui::relabel(&e, &this.leader),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_project_seat_cmd(&mut self, seat_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let gid = self.member_panel.conversation_id.clone();
        self.member_panel.saving = true;
        self.member_panel.error.clear();
        cx.notify();

        let task = invoke::<ConversationDetail>(
            cx,
            "remove_project_seat",
            json!({ "conversationId": gid, "seatId": seat_id }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.saving = false;
                match res {
                    Ok(_) => {
                        this.refresh_list(false, window, cx);
                        this.reload_member_panel(gid.clone(), window, cx);
                        if this.selected.as_deref() == Some(&gid) && this.screen == Screen::Chat {
                            this.select_conversation(gid, window, cx);
                        }
                        this.toast("已撤掉该额外会话", false, cx);
                    }
                    Err(e) => this.member_panel.error = ui::relabel(&e, &this.leader),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_project_roster_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.member_panel.project_draft.as_ref() else { return };
        let Some(detail) = self.member_panel.detail.as_ref() else { return };
        let chosen: Vec<String> = PROJECT_AGENTS
            .iter()
            .filter(|id| p.roster_checked.contains(**id))
            .map(|id| (*id).to_string())
            .collect();
        if chosen.is_empty() {
            self.member_panel.error = "项目至少需要一位成员".into();
            cx.notify();
            return;
        }
        let others: Vec<String> = detail
            .conversation
            .members
            .iter()
            .filter(|id| !PROJECT_AGENTS.contains(&id.as_str()))
            .cloned()
            .collect();
        let mut next_members = chosen.clone();
        next_members.extend(others);

        let coord_agent = p.coordinator.agent.clone();
        let dropped_coord = detail
            .conversation
            .members
            .iter()
            .any(|id| id == &coord_agent)
            && !chosen.contains(&coord_agent);

        let gid = self.member_panel.conversation_id.clone();
        self.member_panel.saving = true;
        self.member_panel.error.clear();
        cx.notify();

        let task = invoke::<crate::types::Conversation>(
            cx,
            "update_group_members",
            json!({ "id": gid, "members": next_members }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.saving = false;
                match res {
                    Ok(_) => {
                        let msg = if dropped_coord {
                            let name = this.global_name(&coord_agent);
                            format!("{} {} 已移出，换回默认{}", ld(&this.leader, false, false), name, ld(&this.leader, true, false))
                        } else {
                            "项目成员已更新".into()
                        };
                        this.refresh_list(false, window, cx);
                        this.reload_member_panel(gid.clone(), window, cx);
                        if this.selected.as_deref() == Some(&gid) && this.screen == Screen::Chat {
                            this.select_conversation(gid, window, cx);
                        }
                        this.toast(msg, false, cx);
                    }
                    Err(e) => this.member_panel.error = ui::relabel(&e, &this.leader),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_project_settings_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.member_panel.project_draft.as_ref() else { return };
        let Some(detail) = self.member_panel.detail.as_ref() else { return };
        if self.member_panel.saving {
            return;
        }
        let roster_update = match compute_project_roster_change(&detail.conversation.members, &p.roster_checked) {
            Ok(update) => update,
            Err(e) => {
                self.member_panel.error = e;
                cx.notify();
                return;
            }
        };
        let cap_entries: Vec<(String, String)> = p
            .spend_cap_inputs
            .iter()
            .map(|(id, inp)| (id.clone(), inp.read(cx).value().to_string()))
            .collect();
        let caps = match parse_spend_caps(&cap_entries) {
            Ok(c) => c,
            Err(e) => {
                self.member_panel.error = e;
                cx.notify();
                return;
            }
        };

        let gid = self.member_panel.conversation_id.clone();
        let coord = p.coordinator.clone();
        let dropped_coord = roster_update
            .as_ref()
            .is_some_and(|next| !next.contains(&coord.agent));
        let tier = p.permission_tier.clone();
        let accept = p.project_accept.clone();
        let grants = p.grants_input.read(cx).value().to_string();
        let seat_choices: Vec<(String, String, String, Option<String>)> = p
            .seats
            .iter()
            .filter(|s| {
                roster_update
                    .as_ref()
                    .is_none_or(|next| next.contains(&s.base_agent))
                    && !s.model.is_empty()
                    && self
                        .runtimes
                        .get(&s.base_agent)
                        .is_some_and(|r| r.connection == "connected")
            })
            .map(|s| {
                (
                    s.chat_id.clone(),
                    s.base_agent.clone(),
                    s.model.clone(),
                    if s.effort.is_empty() {
                        None
                    } else {
                        Some(s.effort.clone())
                    },
                )
            })
            .collect();
        let bindings: Vec<BindingChoice> = diff_session_bindings(
            &p.bindings,
            &p.binding_draft,
            &self.native_sessions.lists,
        )
        .into_iter()
        .filter(|b| {
            roster_update
                .as_ref()
                .is_none_or(|next| next.iter().any(|m| m == base_agent(&b.agent_id)))
        })
        .collect();

        self.member_panel.saving = true;
        self.member_panel.error.clear();
        cx.notify();

        let roster_changed = roster_update.is_some();
        let roster_task = roster_update.map(|next_members| {
            invoke::<crate::types::Conversation>(
                cx,
                "update_group_members",
                json!({ "id": gid, "members": next_members }),
            )
        });
        let coord_agent = coord.agent.clone();

        cx.spawn_in(window, async move |this, cx| {
            // 若成员列表有增减，必须先执行 update_group_members 成功后再写其余配置，
            // 避免并发竞态或把被移出的旧主脑写回覆盖后端重置。
            if let Some(rt) = roster_task {
                if let Err(e) = rt.await {
                    let _ = this.update(cx, |this, cx| {
                        this.member_panel.saving = false;
                        this.member_panel.error = ui::relabel(&e, &this.leader);
                        cx.notify();
                    });
                    return;
                }
            }

            let followup = this.update(cx, |_, cx| {
                let seat_tasks: Vec<_> = seat_choices
                    .into_iter()
                    .map(|(chat_id, agent_id, model, effort)| {
                        invoke::<ConversationDetail>(
                            cx,
                            "set_session_settings",
                            json!({
                                "id": chat_id,
                                "agentId": agent_id,
                                "model": model,
                                "reasoningEffort": effort,
                            }),
                        )
                    })
                    .collect();
                let coord_task = (!dropped_coord).then(|| {
                    invoke::<ConversationDetail>(
                        cx,
                        "set_project_coordinator",
                        json!({ "conversationId": gid, "coordinator": coord }),
                    )
                });
                let perm_task = invoke::<ConversationDetail>(
                    cx,
                    "set_project_permission",
                    json!({ "conversationId": gid, "tier": tier }),
                );
                let accept_task = invoke::<ConversationDetail>(
                    cx,
                    "set_project_accept",
                    json!({ "conversationId": gid, "mode": accept }),
                );
                let grants_task = invoke::<ConversationDetail>(
                    cx,
                    "set_project_grants",
                    json!({ "conversationId": gid, "grants": grants }),
                );
                let caps_task = invoke::<ConversationDetail>(
                    cx,
                    "set_project_spend_cap",
                    json!({ "conversationId": gid, "caps": caps }),
                );
                let bind_task = (!bindings.is_empty()).then(|| {
                    invoke::<Vec<SessionBinding>>(
                        cx,
                        "bind_project_sessions",
                        json!({ "conversationId": gid, "bindings": bindings }),
                    )
                });
                (seat_tasks, coord_task, perm_task, accept_task, grants_task, caps_task, bind_task)
            });

            let res: Result<(), String> = match followup {
                Ok((seat_tasks, coord_task, perm_task, accept_task, grants_task, caps_task, bind_task)) => {
                    async {
                        for t in seat_tasks {
                            t.await?;
                        }
                        if let Some(ct) = coord_task {
                            ct.await?;
                        }
                        perm_task.await?;
                        accept_task.await?;
                        grants_task.await?;
                        caps_task.await?;
                        if let Some(bt) = bind_task {
                            bt.await?;
                        }
                        Ok(())
                    }
                    .await
                }
                Err(_) => return,
            };

            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.saving = false;
                match res {
                    Ok(()) => {
                        this.refresh_list(false, window, cx);
                        this.reload_member_panel(gid.clone(), window, cx);
                        if this.selected.as_deref() == Some(&gid) && this.screen == Screen::Chat {
                            this.select_conversation(gid, window, cx);
                        }
                        let msg = if dropped_coord {
                            let name = this.global_name(&coord_agent);
                            format!(
                                "{} {} 已移出并换回默认{}，其余配置已保存",
                                ld(&this.leader, false, false),
                                name,
                                ld(&this.leader, true, false)
                            )
                        } else if roster_changed {
                            "项目成员与配置已保存".into()
                        } else {
                            "已保存，下一轮生效".into()
                        };
                        this.toast(msg, false, cx);
                    }
                    Err(e) => {
                        this.member_panel.error = ui::relabel(&e, &this.leader);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_group_members_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let members: Vec<String> = self
            .agents
            .iter()
            .filter(|a| self.member_panel.group_members.contains(&a.id))
            .map(|a| a.id.clone())
            .collect();
        if members.is_empty() {
            self.member_panel.error = "至少保留一位成员".into();
            cx.notify();
            return;
        }
        let gid = self.member_panel.conversation_id.clone();
        self.member_panel.saving = true;
        self.member_panel.error.clear();
        cx.notify();

        let task = invoke::<crate::types::Conversation>(
            cx,
            "update_group_members",
            json!({ "id": gid, "members": members }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.saving = false;
                match res {
                    Ok(_) => {
                        this.refresh_list(false, window, cx);
                        this.reload_member_panel(gid.clone(), window, cx);
                        if this.selected.as_deref() == Some(&gid) && this.screen == Screen::Chat {
                            this.select_conversation(gid, window, cx);
                        }
                        this.toast("群聊成员已更新", false, cx);
                    }
                    Err(e) => this.member_panel.error = ui::relabel(&e, &this.leader),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_session_cwd_cmd(
        &mut self,
        cwd: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.member_panel.detail.as_ref() else { return };
        let Some(agent_id) = detail.conversation.members.first().cloned() else { return };
        let cid = detail.conversation.id.clone();
        self.member_panel.saving = true;
        self.member_panel.error.clear();
        cx.notify();

        let task = invoke::<ConversationDetail>(
            cx,
            "set_session_cwd",
            json!({ "conversationId": cid, "agentId": agent_id, "cwd": cwd }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.saving = false;
                match res {
                    Ok(saved) => {
                        if this.detail.as_ref().is_some_and(|d| d.conversation.id == saved.conversation.id) {
                            this.detail = Some(saved.clone());
                        }
                        if let Some(inp) = &this.member_panel.cwd_input {
                            let next = cwd.clone().unwrap_or_default();
                            inp.update(cx, |s, cx| s.set_value(next, window, cx));
                        }
                        this.member_panel.detail = Some(saved);
                        this.toast(
                            if cwd.is_some() {
                                "工作文件夹已保存，下一条消息生效"
                            } else {
                                "已恢复默认工作文件夹"
                            },
                            false,
                            cx,
                        );
                    }
                    Err(e) => {
                        let msg = ui::relabel(&e, &this.leader);
                        this.member_panel.error = msg.clone();
                        this.toast(msg, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_folder_for_panel_cwd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.member_panel.picking_folder || !supports_desktop_only(cx) {
            return;
        }
        self.member_panel.picking_folder = true;
        cx.notify();
        let start = self
            .member_panel
            .cwd_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .filter(|s| !s.is_empty());
        let task = invoke::<Option<String>>(
            cx,
            "pick_folder",
            json!({ "title": "选择工作文件夹", "start": start }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.member_panel.picking_folder = false;
                match res {
                    Ok(Some(path)) => {
                        this.member_panel.cwd_hint.clear();
                        if let Some(inp) = &this.member_panel.cwd_input {
                            inp.update(cx, |s, cx| s.set_value(path, window, cx));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        this.member_panel.cwd_hint = ui::relabel(&e, &this.leader);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_member_from_panel(&mut self, base: String, cx: &mut Context<Self>) {
        let gid = self.member_panel.conversation_id.clone();
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{}", harness_key(&base)), json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(snap) => {
                    let name = this.global_name(&base);
                    this.adopt_runtime(&base, snap, cx);
                    this.load_native_sessions_for(base, None, true, cx);
                    if this.member_panel.conversation_id == gid {
                        if let Some(p) = this.member_panel.project_draft.as_mut() {
                            for seat in &mut p.seats {
                                if seat.model.is_empty() {
                                    if let Some(rt) = this.runtimes.get(&seat.base_agent) {
                                        if let Some(dm) = &rt.default_model {
                                            seat.model = dm.clone();
                                            seat.provider = selected_provider(&rt.models, Some(dm));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    this.toast(format!("{name} 已连接"), false, cx);
                    cx.notify();
                }
                Err(e) => {
                    crate::services_page::remember_pick(&base, true);
                    this.toast(ui::relabel(&e, &this.leader), true, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn render_member_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.member_panel.open {
            return None;
        }
        self.motion.open_overlay("member-panel", OverlayKind::Drawer);
        let drawer_frame = self.motion.overlay_frame("member-panel");
        let vp_w: f32 = window.viewport_size().width.into();
        let drawer_w = 380.0f32.min((vp_w - 32.0).max(260.0));
        let btn = self.btn;
        let detail = self.member_panel.detail.clone();
        let is_project = detail.as_ref().is_some_and(|d| d.project.is_some());
        let is_group = detail.as_ref().is_some_and(|d| d.conversation.kind == "group");
        let panel_title = if is_project {
            "项目成员与会话"
        } else if is_group {
            "群聊成员"
        } else {
            "会话与工作区"
        };

        let body: AnyElement = if self.member_panel.loading && detail.is_none() {
            div()
                .py(px(20.))
                .text_size(px(12.5))
                .text_color(rgb(0x8a90a8))
                .child("正在读取项目成员…")
                .into_any_element()
        } else if let Some(d) = detail.as_ref() {
            if is_project {
                self.render_project_settings_body(d, cx)
            } else if is_group {
                self.render_group_members_body(d, cx)
            } else {
                self.render_direct_panel_body(d, window, cx)
            }
        } else {
            div()
                .py(px(12.))
                .text_size(px(12.5))
                .text_color(rgb(0xad6659))
                .child(if self.member_panel.error.is_empty() {
                    "未能读取会话信息".to_string()
                } else {
                    self.member_panel.error.clone()
                })
                .into_any_element()
        };

        let saving = self.member_panel.saving;
        let err_msg = self.member_panel.error.clone();
        let footer: Option<AnyElement> = detail.as_ref().and_then(|_| {
            if is_project {
                Some(
                    div()
                        .flex_none()
                        .px(px(16.))
                        // .panel-footer（theme.css:211）：padding 10px 0 2px，它 sticky 在 .members-body 的 16px 底部内边距里。
                        .pt(px(10.))
                        .pb(px(18.))
                        .border_t_1()
                        .border_color(rgba(LINE))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .when(!err_msg.is_empty(), |d| {
                            d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err_msg.clone()))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    panel_secondary_button("proj-settings-cancel", btn, "收起", false)
                                        .on_click(cx.listener(|this, _, _, cx| this.close_member_panel(cx))),
                                )
                                .child(
                                    primary_button("proj-settings-save", btn, if saving { "保存中…" } else { "保存" }, saving)
                                        .h(px(32.))
                                        .rounded(px(8.))
                                        .when(!saving, |d| {
                                            d.on_click(cx.listener(|this, _, window, cx| this.save_project_settings_cmd(window, cx)))
                                        }),
                                ),
                        )
                        .into_any_element(),
                )
            } else if is_group {
                Some(
                    div()
                        .flex_none()
                        .px(px(16.))
                        // .panel-footer（theme.css:211）：padding 10px 0 2px，它 sticky 在 .members-body 的 16px 底部内边距里。
                        .pt(px(10.))
                        .pb(px(18.))
                        .border_t_1()
                        .border_color(rgba(LINE))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .when(!err_msg.is_empty(), |d| {
                            d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err_msg.clone()))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child("至少保留一位成员"))
                                .child(
                                    primary_button("grp-save-members", btn, if saving { "保存中…" } else { "保存成员" }, saving)
                                        .h(px(32.))
                                        .rounded(px(8.))
                                        .when(!saving, |d| {
                                            d.on_click(cx.listener(|this, _, window, cx| this.save_group_members_cmd(window, cx)))
                                        }),
                                ),
                        )
                        .into_any_element(),
                )
            } else {
                None
            }
        });

        // 点击面板外任意处收起（main.ts pointerdown outside 逻辑；避开顶部 68px 标题栏与窗口控制钮）
        Some(
            div()
                .id("member-panel-backdrop")
                .absolute()
                .top(px(68.))
                .left_0()
                .right_0()
                .bottom_0()
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        if p.open_dropdown.is_some() {
                            p.open_dropdown = None;
                            cx.notify();
                            return;
                        }
                    }
                    this.close_member_panel(cx);
                }))
                .child(
                    div()
                        .id("members-panel")
                        .absolute()
                        .top(px(10.))
                        .right(px(10.0 - drawer_frame.offset_x))
                        .bottom(px(10.))
                        .w(px(drawer_w))
                        .opacity(drawer_frame.opacity)
                        .rounded(px(18.))
                        // theme.css:182-184：rgb(250 250 255 / .9) + backdrop-filter: blur(22px)。
                        // GPUI 这一层没有背景模糊，90% 会把后面的紫钮轮廓透出来（v4 审图 13/14），把那档模糊折算成不透明度：97%。
                        .bg(rgba(0xfafafff7))
                        .border_1()
                        .border_color(rgba(0xffffffe6))
                        // d2ae647: .members-panel { box-shadow: none; }
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = this.member_panel.project_draft.as_mut() {
                                if p.open_dropdown.is_some() {
                                    p.open_dropdown = None;
                                    cx.notify();
                                }
                            }
                        }))
                        .child(
                            div()
                                .flex_none()
                                .pl(px(20.))
                                .pr(px(14.))
                                .pt(px(14.))
                                .pb(px(10.))
                                .border_b_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(panel_title))
                                .child(
                                    div()
                                        .id("close-members")
                                        .size(px(34.))
                                        .rounded(px(8.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xffffffcc)))
                                        .tooltip(ui::hover_tip("关闭"))
                                        .on_click(cx.listener(|this, _, _, cx| this.close_member_panel(cx)))
                                        .child(icon("close", 16., rgb(0x666d8c))),
                                ),
                        )
                        .child(
                            div()
                                .id("members-body")
                                .track_scroll(&self.member_panel.scroll)
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .px(px(16.))
                                .pt(px(14.))
                                .pb(px(16.))
                                .flex()
                                .flex_col()
                                // .members-body（theme.css:190）：padding 14px 16px 16px、gap 14px。
                                .gap(px(14.))
                                .child(body),
                        )
                        .children(footer),
                )
                .into_any_element(),
        )
    }

    fn render_project_settings_body(
        &mut self,
        detail: &ConversationDetail,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (
            open_dd,
            coord,
            coord_provider,
            leader_input,
            seats_snapshot,
            bindings_snapshot,
            roster_checked,
            new_seat_agent,
            new_seat_label,
            perm_tier,
            accept_mode,
            grants_input,
            cap_inputs,
        ) = {
            let Some(p) = self.member_panel.project_draft.as_ref() else {
                return div().into_any_element();
            };
            (
                p.open_dropdown.clone(),
                p.coordinator.clone(),
                p.coordinator_provider.clone(),
                p.leader_input.clone(),
                p.seats.clone(),
                p.bindings.clone(),
                p.roster_checked.clone(),
                p.new_seat_agent.clone(),
                p.new_seat_label.clone(),
                p.permission_tier.clone(),
                p.project_accept.clone(),
                p.grants_input.clone(),
                p.spend_cap_inputs.clone(),
            )
        };
        let btn = self.btn;
        let leader = self.leader.clone();
        let gid = detail.conversation.id.clone();
        let saving = self.member_panel.saving;
        let project_busy = should_disable_project_roster(
            self.discussions_latest.as_ref(),
            &self.live_brain_jobs,
            &gid,
        );

        // 收集项目内的成员 id 列表
        let mut ids: Vec<String> = Vec::new();
        for s in &seats_snapshot {
            if !ids.contains(&s.base_agent) {
                ids.push(s.base_agent.clone());
            }
        }
        if ids.is_empty() {
            for m in &detail.conversation.members {
                if PROJECT_AGENTS.contains(&m.as_str()) && !ids.contains(m) {
                    ids.push(m.clone());
                }
            }
        }

        // 主脑配置卡片（与 src/project_settings.ts 一致：面板直接从 Leader 开始，切换/解绑项目走项目横幅与会话设置）
        let coord_rt = self.runtimes.get(&coord.agent).cloned();
        let coord_models = coord_rt.as_ref().map(|r| r.models.clone()).unwrap_or_default();
        let coord_providers = model_providers(&coord_models);
        let coord_selected_model = coord.model.clone().unwrap_or_default();
        let coord_efforts = coord_models
            .iter()
            .find(|m| {
                m.id == coord
                    .model
                    .as_deref()
                    .or_else(|| coord_rt.as_ref().and_then(|r| r.default_model.as_deref()))
                    .unwrap_or("")
            })
            .map(|m| m.efforts.clone())
            .unwrap_or_default();
        let coord_model_label = if coord_selected_model.is_empty() {
            "沿用该成员项目配置".into()
        } else {
            coord_models
                .iter()
                .find(|m| m.id == coord_selected_model)
                .map(|m| if m.name.is_empty() { m.id.clone() } else { m.name.clone() })
                .unwrap_or_else(|| coord_selected_model.clone())
        };
        let coord_effort_label = coord
            .effort
            .as_deref()
            .map(|e| effort_label(e).to_string())
            .unwrap_or_else(|| "沿用该成员项目配置".into());
        let brain_seat = bindings_snapshot.iter().find(|b| is_brain(&b.agent_id)).cloned();
        let brain_unchanged = detail
            .project_coordinator
            .as_ref()
            .is_none_or(|c| c.agent == coord.agent);

        let coord_agent_options: Vec<(String, String)> = ids
            .iter()
            .map(|id| (id.clone(), self.global_name(id)))
            .collect();

        let mut coord_card = panel_fieldset()
            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(leader.clone()))
            .child(self.render_panel_select(
                "coord-agent",
                &format!("{}由谁当", ld(&leader, false, true)),
                &self.global_name(&coord.agent),
                open_dd.as_deref() == Some("coord-agent"),
                coord_agent_options
                    .into_iter()
                    .map(|(val, lbl)| (val, lbl, false))
                    .collect(),
                coord.agent.clone(),
                Box::new(|this, val| {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        p.coordinator.agent = val.clone();
                        p.coordinator.model = None;
                        p.coordinator.effort = None;
                        let models = this.runtimes.get(&val).map(|r| r.models.clone()).unwrap_or_default();
                        p.coordinator_provider = selected_provider(&models, None);
                    }
                }),
                cx,
            ));

        if coord_providers.len() > 1 {
            let p_name = coord_providers
                .iter()
                .find(|pr| pr.id == coord_provider)
                .map(|pr| pr.name.clone())
                .unwrap_or_else(|| coord_provider.clone());
            let prov_opts: Vec<(String, String, bool)> = coord_providers
                .iter()
                .map(|pr| (pr.id.clone(), pr.name.clone(), false))
                .collect();
            coord_card = coord_card.child(self.render_panel_select(
                "coord-provider",
                "提供商",
                &p_name,
                open_dd.as_deref() == Some("coord-provider"),
                prov_opts,
                coord_provider.clone(),
                Box::new(|this, val| {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        p.coordinator_provider = val.clone();
                        let models = this
                            .runtimes
                            .get(&p.coordinator.agent)
                            .map(|r| r.models.clone())
                            .unwrap_or_default();
                        let first = model_providers(&models)
                            .into_iter()
                            .find(|pr| pr.id == val)
                            .and_then(|pr| pr.models.into_iter().next());
                        p.coordinator.model = first;
                        p.coordinator.effort = None;
                    }
                }),
                cx,
            ));
        }

        let coord_model_choices: Vec<(String, String, bool)> = std::iter::once((
            String::new(),
            "沿用该成员项目配置".to_string(),
            false,
        ))
        .chain(
            coord_models
                .iter()
                .filter(|m| {
                    coord_providers.len() <= 1
                        || m.provider_id.as_deref().unwrap_or("__default__") == coord_provider
                })
                .map(|m| {
                    (
                        m.id.clone(),
                        if m.name.is_empty() { m.id.clone() } else { m.name.clone() },
                        false,
                    )
                }),
        )
        .collect();

        coord_card = coord_card
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        div().flex_1().min_w_0().child(self.render_panel_select_menu(
                            "coord-model",
                            &format!("{}模型", ld(&leader, false, true)),
                            &coord_model_label,
                            open_dd.as_deref() == Some("coord-model"),
                            false,
                            220.,
                            coord_model_choices,
                            coord_selected_model.clone(),
                            Box::new(|this, val| {
                                if let Some(p) = this.member_panel.project_draft.as_mut() {
                                    p.coordinator.model = if val.is_empty() { None } else { Some(val) };
                                    p.coordinator.effort = None;
                                }
                            }),
                            cx,
                        )),
                    )
                    .child(
                        div().flex_1().min_w_0().child(self.render_panel_select_menu(
                            "coord-effort",
                            &format!("{}思考强度", ld(&leader, false, true)),
                            &coord_effort_label,
                            open_dd.as_deref() == Some("coord-effort"),
                            false,
                            170.,
                            std::iter::once((String::new(), "沿用该成员项目配置".to_string(), false))
                                .chain(
                                    coord_efforts
                                        .iter()
                                        .map(|e| (e.clone(), effort_label(e).to_string(), false)),
                                )
                                .collect(),
                            coord.effort.clone().unwrap_or_default(),
                            Box::new(|this, val| {
                                if let Some(p) = this.member_panel.project_draft.as_mut() {
                                    p.coordinator.effort = if val.is_empty() { None } else { Some(val) };
                                }
                            }),
                            cx,
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x8a90a8)).child("称呼"))
                    .child(
                        div()
                            .id("proj-leader-name-wrap")
                            .h(px(32.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .tooltip(ui::hover_tip(format!("自定义{}称呼（最多 20 字），全局生效", ld(&leader, false, true))))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                if ev.keystroke.key.as_str().eq_ignore_ascii_case("escape") {
                                    cx.stop_propagation();
                                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                                        let prev = p.leader_synced.clone();
                                        p.leader_input.update(cx, |s, cx| s.set_value(prev, window, cx));
                                    }
                                    cx.notify();
                                }
                            }))
                            .child(div().flex_1().min_w_0().child(Input::new(&leader_input).appearance(false).text_size(px(12.5)))),
                    ),
            );

        if let Some(bs) = brain_seat.filter(|_| brain_unchanged) {
            coord_card = coord_card.child(self.render_seat_session_binding(&bs, open_dd.as_deref(), cx));
        }

        coord_card = coord_card.child(
            div()
                .text_size(px(11.5))
                .line_height(px(18.))
                .text_color(rgb(0x8a90a8))
                .child(format!("你的话先到{}，由它派活和收尾，建议配强模型。", ld(&leader, true, false))),
        );

        // 3) 每个成员席位卡片
        let mut seat_cards: Vec<AnyElement> = Vec::new();
        for seat in &seats_snapshot {
            let sid = seat.seat_id.clone();
            let base = seat.base_agent.clone();
            let rt = self.runtimes.get(&base).cloned();
            let connected = rt.as_ref().is_some_and(|r| r.connection == "connected");
            let models = rt.as_ref().map(|r| r.models.clone()).unwrap_or_default();
            let providers = model_providers(&models);
            let face = self.agent_face(&base);
            let global_n = self.global_name(&base);
            let extra_seat = is_seat(&sid) && !is_brain(&sid);

            let mut card = panel_fieldset().child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::face(&face, 22., 6., 1.))
                    .child(
                        div()
                            .id(SharedString::from(format!("seat-rename-wrap-{sid}")))
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(7.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .tooltip(ui::hover_tip("改这个成员在项目里的名字，按 Enter 保存（留空恢复默认）"))
                            .on_key_down(cx.listener({
                                let sid_esc = sid.clone();
                                move |this, ev: &KeyDownEvent, window, cx| {
                                    if ev.keystroke.key.as_str().eq_ignore_ascii_case("escape") {
                                        cx.stop_propagation();
                                        if let Some(p) = this.member_panel.project_draft.as_mut() {
                                            if let Some(seat) = p.seats.iter_mut().find(|s| s.seat_id == sid_esc) {
                                                let prev = seat.last_saved_label.clone();
                                                seat.rename_input.update(cx, |s, cx| s.set_value(prev, window, cx));
                                            }
                                        }
                                        cx.notify();
                                    }
                                }
                            }))
                            .child(div().flex_1().min_w_0().child(Input::new(&seat.rename_input).appearance(false).text_size(px(12.)))),
                    )
                    .child(div().text_size(px(11.)).text_color(rgb(0x8a90a8)).child(format!("{global_n} 的会话")))
                        .when(extra_seat, |d| {
                            let sid_rm = sid.clone();
                            d.child(
                                panel_secondary_button(
                                    SharedString::from(format!("rm-seat-{sid}")),
                                    btn,
                                    "撤掉",
                                    saving,
                                )
                                .h(px(24.))
                                .px(px(6.))
                                .when(!saving, |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        this.remove_project_seat_cmd(sid_rm.clone(), window, cx);
                                    }))
                                }),
                            )
                        }),
            );

            if providers.len() > 1 {
                let sid_p = sid.clone();
                let cur_p = seat.provider.clone();
                let p_name = providers
                    .iter()
                    .find(|pr| pr.id == cur_p)
                    .map(|pr| pr.name.clone())
                    .unwrap_or_else(|| cur_p.clone());
                let opts: Vec<(String, String, bool)> = providers
                    .iter()
                    .map(|pr| (pr.id.clone(), pr.name.clone(), false))
                    .collect();
                card = card.child(self.render_panel_select(
                    &format!("seat-prov-{sid}"),
                    "提供商",
                    &p_name,
                    open_dd.as_deref() == Some(&format!("seat-prov-{sid}")),
                    opts,
                    cur_p,
                    Box::new(move |this, val| {
                        if let Some(p) = this.member_panel.project_draft.as_mut() {
                            if let Some(s) = p.seats.iter_mut().find(|s| s.seat_id == sid_p) {
                                s.provider = val.clone();
                                let models = this
                                    .runtimes
                                    .get(&s.base_agent)
                                    .map(|r| r.models.clone())
                                    .unwrap_or_default();
                                s.model = model_providers(&models)
                                    .into_iter()
                                    .find(|pr| pr.id == val)
                                    .and_then(|pr| pr.models.into_iter().next())
                                    .unwrap_or_default();
                                s.effort.clear();
                            }
                        }
                    }),
                    cx,
                ));
            }

            let mut model_opts: Vec<(String, String, bool)> = vec![(
                String::new(),
                "连接后选择模型".to_string(),
                false,
            )];
            for m in &models {
                if providers.len() <= 1
                    || m.provider_id.as_deref().unwrap_or("__default__") == seat.provider
                {
                    model_opts.push((
                        m.id.clone(),
                        if m.name.is_empty() { m.id.clone() } else { m.name.clone() },
                        false,
                    ));
                }
            }
            if !seat.model.is_empty() && !models.iter().any(|m| m.id == seat.model) {
                model_opts.push((
                    seat.model.clone(),
                    format!("{} · 待连接核对", seat.model),
                    false,
                ));
            }
            let model_label = if seat.model.is_empty() {
                "连接后选择模型".into()
            } else {
                models
                    .iter()
                    .find(|m| m.id == seat.model)
                    .map(|m| if m.name.is_empty() { m.id.clone() } else { m.name.clone() })
                    .unwrap_or_else(|| format!("{} · 待连接核对", seat.model))
            };
            let sid_m = sid.clone();
            card = card.child(self.render_panel_select(
                &format!("seat-model-{sid}"),
                "模型",
                &model_label,
                open_dd.as_deref() == Some(&format!("seat-model-{sid}")),
                model_opts,
                seat.model.clone(),
                Box::new(move |this, val| {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        if let Some(s) = p.seats.iter_mut().find(|s| s.seat_id == sid_m) {
                            s.model = val;
                            s.effort.clear();
                        }
                    }
                }),
                cx,
            ));

            let efforts = models
                .iter()
                .find(|m| m.id == seat.model)
                .map(|m| m.efforts.clone())
                .unwrap_or_default();
            let effort_opts: Vec<(String, String, bool)> =
                std::iter::once((String::new(), "模型默认".to_string(), false))
                    .chain(
                        efforts
                            .iter()
                            .map(|e| (e.clone(), effort_label(e).to_string(), false)),
                    )
                    .collect();
            let effort_lbl: String = if seat.effort.is_empty() {
                "模型默认".into()
            } else {
                effort_label(&seat.effort).into()
            };
            let sid_e = sid.clone();
            card = card.child(self.render_panel_select(
                &format!("seat-effort-{sid}"),
                "思考强度",
                &effort_lbl,
                open_dd.as_deref() == Some(&format!("seat-effort-{sid}")),
                effort_opts,
                seat.effort.clone(),
                Box::new(move |this, val| {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        if let Some(s) = p.seats.iter_mut().find(|s| s.seat_id == sid_e) {
                            s.effort = val;
                        }
                    }
                }),
                cx,
            ));

            if let Some(sb) = bindings_snapshot.iter().find(|b| b.agent_id == sid) {
                card = card.child(self.render_seat_session_binding(sb, open_dd.as_deref(), cx));
            }

            let base_conn = base.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(if connected { rgb(0x52a878) } else { rgb(0xb8becb) }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(0x8a90a8))
                                    .child(if connected { "已连接" } else { "连接后才能读模型目录" }),
                            ),
                    )
                    .when(!connected, |d| {
                        d.child(
                            panel_secondary_button(
                                SharedString::from(format!("seat-conn-{sid}")),
                                btn,
                                "连接",
                                false,
                            )
                            .h(px(24.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.connect_member_from_panel(base_conn.clone(), cx);
                            })),
                        )
                    }),
            );

            seat_cards.push(card.into_any_element());
        }

        // 4) 折叠节 1：参与成员与多开会话
        let sec1_key = "参与成员与多开会话";
        let sec1_open = self.member_panel.open_sections.contains(sec1_key);
        let roster_faces: Vec<_> = PROJECT_AGENTS.iter().map(|id| self.agent_face(id)).collect();
        let roster_names: Vec<_> = PROJECT_AGENTS.iter().map(|id| self.global_name(id)).collect();
        let roster_rows: Vec<AnyElement> = PROJECT_AGENTS
            .iter()
            .zip(roster_faces)
            .zip(roster_names)
            .enumerate()
            .map(|(i, ((id, face), name))| {
                let checked = roster_checked.contains(*id);
                let aid = (*id).to_string();
                let mut row = div()
                    .id(("roster-opt", i))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(if checked { btn.opacity(0.14) } else { rgba(0xffffff73).into() })
                    .border_1()
                    .border_color(if checked { btn.opacity(0.35) } else { rgba(LINE).into() })
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(project_busy, |d| d.opacity(0.55))
                    .when(!project_busy, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.member_panel.project_draft.as_mut() {
                                if p.roster_checked.contains(&aid) {
                                    p.roster_checked.remove(&aid);
                                } else {
                                    p.roster_checked.insert(aid.clone());
                                }
                                cx.notify();
                            }
                        }))
                    })
                    .child(ui::checkbox(("roster-cb", i), checked, btn, project_busy))
                    .child(ui::face(&face, 20., 6., 0.))
                    .child(div().text_size(px(12.)).text_color(rgba(INK)).child(name));
                if project_busy {
                    row = row.tooltip(ui::hover_tip("正在跑任务或讨论，完事后再增减成员"));
                }
                row.into_any_element()
            })
            .collect();

        let roster_btn_disabled = saving || project_busy;
        let mut sec1 = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .id("sec-roster-toggle")
                    .py(px(6.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.member_panel.open_sections.contains("参与成员与多开会话") {
                            this.member_panel.open_sections.remove("参与成员与多开会话");
                            this.motion.close_fold("member-panel-roster");
                        } else {
                            this.member_panel.open_sections.insert("参与成员与多开会话".into());
                            this.motion.open_fold("member-panel-roster");
                        }
                        cx.notify();
                    }))
                    .child(div().text_size(px(12.)).text_color(rgba(ACCENT2)).child(if sec1_open { "⌄" } else { "›" }))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(sec1_key)),
            );
        if sec1_open {
            let fold_body = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    panel_fieldset()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("项目成员"))
                        .child(div().flex().flex_col().gap(px(6.)).children(roster_rows))
                        .child(
                            panel_secondary_button("roster-save-btn", btn, "更新成员", roster_btn_disabled)
                                .when(!roster_btn_disabled, |d| {
                                    d.on_click(cx.listener(|this, _, window, cx| this.update_project_roster_cmd(window, cx)))
                                }),
                        )
                        .when(project_busy, |d| {
                            d.child(div().text_size(px(11.5)).line_height(px(18.)).text_color(rgb(0xb5873a)).child("正在跑任务或讨论，完事后再增减成员"))
                        })
                        .child(div().text_size(px(11.5)).line_height(px(18.)).text_color(rgb(0x8a90a8)).child("至少保留一位。新加的成员会马上建好专属会话；移出时聊天记录与文件不变，以后再勾上就能继续用。")),
                )
                .child(
                    panel_fieldset()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("同一成员多开会话"))
                        .child(self.render_panel_select(
                            "new-seat-agent",
                            "成员",
                            &self.global_name(&new_seat_agent),
                            open_dd.as_deref() == Some("new-seat-agent"),
                            ids.iter()
                                .map(|id| (id.clone(), self.global_name(id), false))
                                .collect(),
                            new_seat_agent,
                            Box::new(|this, val| {
                                if let Some(p) = this.member_panel.project_draft.as_mut() {
                                    p.new_seat_agent = val;
                                }
                            }),
                            cx,
                        ))
                        .child(
                            div()
                                .h(px(32.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff73))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(Input::new(&new_seat_label).appearance(false).text_size(px(12.)))),
                        )
                        .child(
                            panel_secondary_button("seat-add-btn", btn, "再开一个会话", saving)
                                .when(!saving, |d| {
                                    d.on_click(cx.listener(|this, _, window, cx| this.add_project_seat_cmd(window, cx)))
                                }),
                        )
                        .child(div().text_size(px(11.5)).line_height(px(18.)).text_color(rgb(0x8a90a8)).child(format!("同一成员最多开 4 个平行会话（如一个写代码一个审稿），{}会把每个会话当作一位成员来派活。不改其他配置只增删会话即时生效。", ld(&leader, false, true)))),
                );
            sec1 = sec1.child(self.motion.apply_fold_in("member-panel-roster", fold_body));
        }

        // 5) 折叠节 2：权限、授权与花费
        let sec2_key = "权限、授权与花费";
        let sec2_open = self.member_panel.open_sections.contains(sec2_key);

        let mut sec2 = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .id("sec-grants-toggle")
                    .py(px(6.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.member_panel.open_sections.contains("权限、授权与花费") {
                            this.member_panel.open_sections.remove("权限、授权与花费");
                            this.motion.close_fold("member-panel-grants");
                        } else {
                            this.member_panel.open_sections.insert("权限、授权与花费".into());
                            this.motion.open_fold("member-panel-grants");
                        }
                        cx.notify();
                    }))
                    .child(div().text_size(px(12.)).text_color(rgba(ACCENT2)).child(if sec2_open { "⌄" } else { "›" }))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(sec2_key)),
            );
        if sec2_open {
            let fold_body = div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    panel_fieldset()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("权限档"))
                        .children([
                            ("full", "全权", "不拦，成员按长期授权办事。"),
                            ("write", "只改工作树", "成员改各自 worktree（独立分支工作目录），能跑读与测试命令，不能推送/发版/合进主线；你要合并时再在协作问答点批。"),
                            ("read", "只读", "成员只能读代码与跑只读检查命令，写改和发版全部拦住（问你的权限提示也会附带这个边界）。"),
                        ].into_iter().enumerate().map(|(i, (val, name, note))| {
                            let on = perm_tier == val;
                            div()
                                .id(("perm-tier", i))
                                .p(px(8.))
                                .rounded(px(8.))
                                .bg(if on { btn.opacity(0.12) } else { transparent_black() })
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                                        p.permission_tier = val.into();
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .mt(px(3.))
                                        .size(px(14.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(if on { btn } else { rgb(0xb0b7c8).into() })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(on, |d| d.child(div().size(px(8.)).rounded_full().bg(btn))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child(name))
                                        .child(div().text_size(px(11.5)).line_height(px(17.)).text_color(rgb(0x8a90a8)).child(note)),
                                )
                        })),
                )
                .child(
                    // d2ae647 (06995ea): 成员面板「长期授权」textarea 扁平化（45% 白底 + 细线 + 无阴影）
                    panel_fieldset()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("长期授权"))
                        .child(
                            div()
                                .p(px(8.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff73))
                                .border_1()
                                .border_color(rgba(LINE))
                                .child(Textarea::new(&grants_input).appearance(false).min_h(px(64.)).max_h(px(140.)).text_size(px(12.))),
                        )
                        .child(div().text_size(px(11.5)).line_height(px(18.)).text_color(rgb(0x8a90a8)).child(format!("写在这里的授权每次协作都算你亲口说的：{}可以直接派推送、部署这类活，成员也认。只授权这一个项目，不牵连别处，随时能改、清空就收回。", ld(&leader, false, true)))),
                )
                .child(
                    panel_fieldset()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("每日花费上限"))
                        .children(cap_inputs.into_iter().map(|(aid, inp)| {
                            let name = self.global_name(&aid);
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().w(px(76.)).text_size(px(12.)).text_color(rgba(INK)).truncate().child(name))
                                .child(
                                    div()
                                        .w(px(110.))
                                        .h(px(30.))
                                        .px(px(8.))
                                        .rounded(px(8.))
                                        .bg(rgba(0xffffff73))
                                        .border_1()
                                        .border_color(rgba(LINE))
                                        .flex()
                                        .items_center()
                                        .child(div().flex_1().min_w_0().child(Input::new(&inp).appearance(false).text_size(px(12.)))),
                                )
                                .child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child("美元 / 天"))
                        }))
                        .child(div().text_size(px(11.5)).line_height(px(18.)).text_color(rgb(0x8a90a8)).child("按日重置，超出后只暂停该成员继续派活。留空就是不限。订阅账号不按 token 扣钱，不拦。")),
                )
                .child(
                    panel_fieldset()
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("其他项目的需求"))
                        .children([
                            ("accept", "直接接", format!("别的项目的{}提来的需求直接交给本项目的{}，它排进计划按顺序做。", ld(&leader, true, true), ld(&leader, true, false))),
                            ("ask", "先问我", "每件需求先挂到协作问答，你点了「接」才开始做。".into()),
                            ("deny", "不接", "别的项目找不到本项目。".into()),
                        ].into_iter().enumerate().map(|(i, (val, name, note))| {
                            let on = accept_mode == val;
                            div()
                                .id(("proj-accept", i))
                                .p(px(8.))
                                .rounded(px(8.))
                                .bg(if on { btn.opacity(0.12) } else { transparent_black() })
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                                        p.project_accept = val.into();
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .mt(px(3.))
                                        .size(px(14.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(if on { btn } else { rgb(0xb0b7c8).into() })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(on, |d| d.child(div().size(px(8.)).rounded_full().bg(btn))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child(name))
                                        .child(div().text_size(px(11.5)).line_height(px(17.)).text_color(rgb(0x8a90a8)).child(note)),
                                )
                        })),
                );
            sec2 = sec2.child(self.motion.apply_fold_in("member-panel-grants", fold_body));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(coord_card)
            .children(seat_cards)
            .child(sec1)
            .child(sec2)
            .into_any_element()
    }

    fn render_seat_session_binding(
        &self,
        binding: &SessionBinding,
        open_dd: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = base_agent(&binding.agent_id).to_string();
        let lists = &self.native_sessions.lists;
        let load_err = self.native_sessions.errors.get(&base).cloned();
        let loading = self.native_sessions.loading.contains(&base);
        let draft_val = self
            .member_panel
            .project_draft
            .as_ref()
            .and_then(|p| p.binding_draft.get(&binding.agent_id))
            .cloned()
            .unwrap_or_else(|| binding.native_session_id.clone());
        let selected_id = draft_val.clone().unwrap_or_default();
        let sessions = lists.get(&base).cloned().unwrap_or_default();

        let current_label = if selected_id.is_empty() {
            "＋ 新建会话（不绑定）".into()
        } else if let Some(found) = sessions.iter().find(|s| s.id == selected_id) {
            format!(
                "{} · {}",
                normalize_session_title(found.title.as_deref()),
                format_session_when(found.updated_at.as_deref())
            )
        } else {
            format!("当前绑定 · {}", short_session_id(&selected_id))
        };

        let mut opts: Vec<(String, String, bool)> = vec![(
            String::new(),
            "＋ 新建会话（不绑定）".to_string(),
            false,
        )];
        for s in &sessions {
            let mine = binding.native_session_id.as_deref() == Some(s.id.as_str());
            let taken = !mine && s.occupied_by.as_deref().is_some_and(|o| !o.is_empty());
            let title = normalize_session_title(s.title.as_deref());
            let prefix = if mine { "● " } else { "" };
            let suffix = if taken {
                format!(" · 已被「{}」占用", s.occupied_by.as_deref().unwrap_or(""))
            } else {
                String::new()
            };
            opts.push((
                s.id.clone(),
                format!("{prefix}{title} · {}{suffix}", format_session_when(s.updated_at.as_deref())),
                taken,
            ));
        }
        if !selected_id.is_empty() && !sessions.iter().any(|s| s.id == selected_id) {
            opts.push((
                selected_id.clone(),
                format!("当前绑定 · {}（列表里未找到）", short_session_id(&selected_id)),
                false,
            ));
        }

        let seat_id = binding.agent_id.clone();
        let dd_key = format!("seat-bind-{seat_id}");
        let note: AnyElement = if let Some(err) = load_err {
            let base_c = base.clone();
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_1().min_w_0().text_size(px(11.)).text_color(rgb(0x8a90a8)).truncate().child(err))
                .child(
                    panel_secondary_button(
                        SharedString::from(format!("bind-conn-{seat_id}")),
                        self.btn,
                        "连接后读取",
                        false,
                    )
                    .h(px(22.))
                    .px(px(6.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.connect_member_from_panel(base_c.clone(), cx);
                    })),
                )
                .into_any_element()
        } else if loading {
            div().text_size(px(11.)).text_color(rgb(0x8a90a8)).child("正在读取已有会话…").into_any_element()
        } else if binding.busy {
            div().text_size(px(11.)).text_color(rgb(0xb5873a)).child("正在执行任务，结束后可切换").into_any_element()
        } else {
            div()
                .text_size(px(11.))
                .text_color(rgb(0x8a90a8))
                .child(if sessions.is_empty() {
                    "这位成员还没有可列出的会话，将新建".to_string()
                } else {
                    format!("{} 个已有会话 · 只续接，不改动原会话设置", sessions.len())
                })
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.render_panel_select_disabled(
                &dd_key,
                "原生会话",
                &current_label,
                open_dd == Some(dd_key.as_str()),
                binding.busy,
                opts,
                selected_id,
                Box::new(move |this, val| {
                    if let Some(p) = this.member_panel.project_draft.as_mut() {
                        p.binding_draft.insert(
                            seat_id.clone(),
                            if val.is_empty() { None } else { Some(val) },
                        );
                    }
                }),
                cx,
            ))
            .child(note)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_panel_select(
        &self,
        key: &str,
        label: &str,
        display_value: &str,
        open: bool,
        options: Vec<(String, String, bool)>,
        current_val: String,
        on_pick: Box<dyn Fn(&mut Hub, String) + 'static>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_panel_select_disabled(
            key,
            label,
            display_value,
            open,
            false,
            options,
            current_val,
            on_pick,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_panel_select_disabled(
        &self,
        key: &str,
        label: &str,
        display_value: &str,
        open: bool,
        disabled: bool,
        options: Vec<(String, String, bool)>,
        current_val: String,
        on_pick: Box<dyn Fn(&mut Hub, String) + 'static>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_panel_select_menu(
            key,
            label,
            display_value,
            open,
            disabled,
            280.,
            options,
            current_val,
            on_pick,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_panel_select_menu(
        &self,
        key: &str,
        label: &str,
        display_value: &str,
        open: bool,
        disabled: bool,
        menu_min_w: f32,
        options: Vec<(String, String, bool)>,
        current_val: String,
        on_pick: Box<dyn Fn(&mut Hub, String) + 'static>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let btn = self.btn;
        let key_toggle = key.to_string();
        let on_pick = std::rc::Rc::new(on_pick);
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().text_size(px(12.)).text_color(rgb(0x8a90a8)).child(label.to_string()))
            .child(
                flat_dropdown_trigger(SharedString::from(format!("dd-{key}")), open, btn)
                    .when(disabled, |d| d.opacity(0.55))
                    .when(!disabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = this.member_panel.project_draft.as_mut() {
                                p.open_dropdown = if p.open_dropdown.as_deref() == Some(key_toggle.as_str()) {
                                    None
                                } else {
                                    Some(key_toggle.clone())
                                };
                            }
                            cx.notify();
                        }))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(display_value.to_string()))
                    .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
            )
            .when(open && !disabled, |d| {
                let menu_content = div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .children(options.into_iter().enumerate().map(|(idx, (val, text, item_disabled))| {
                        let selected = val == current_val;
                        let cb = on_pick.clone();
                        div()
                            .id(SharedString::from(format!("dd-opt-{key}-{idx}")))
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .text_color(if item_disabled {
                                rgb(0xa2a9bc)
                            } else if selected {
                                rgba(INK)
                            } else {
                                rgb(0x4b5373)
                            })
                            .when(selected, |d| d.bg(btn.opacity(0.14)))
                            .when(!item_disabled, |d| {
                                d.cursor_pointer()
                                    .hover(move |d| d.bg(btn.opacity(0.10)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        cb(this, val.clone());
                                        if let Some(p) = this.member_panel.project_draft.as_mut() {
                                            p.open_dropdown = None;
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(text)
                    }))
                    .into_any_element();
                d.child(ui::dropdown_overlay(
                    SharedString::from(format!("dd-menu-{key}")),
                    58.,
                    menu_min_w,
                    200.,
                    menu_content,
                ))
            })
            .into_any_element()
    }

    fn render_group_members_body(
        &mut self,
        detail: &ConversationDetail,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let btn = self.btn;
        let _gid = &detail.conversation.id;

        let agents = self.agents.clone();
        let faces: Vec<_> = agents.iter().map(|a| self.agent_face(&a.id)).collect();
        let group_members = self.member_panel.group_members.clone();
        let rows: Vec<AnyElement> = agents
            .into_iter()
            .zip(faces)
            .enumerate()
            .map(|(i, (agent, face))| {
                let checked = group_members.contains(&agent.id);
                let aid = agent.id.clone();
                div()
                    .id(("grp-member-opt", i))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(9.))
                    .bg(if checked { btn.opacity(0.14) } else { transparent_black() })
                    .hover(|d| d.bg(rgba(0xffffff80)))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.member_panel.group_members.contains(&aid) {
                            this.member_panel.group_members.remove(&aid);
                        } else {
                            this.member_panel.group_members.insert(aid.clone());
                        }
                        cx.notify();
                    }))
                    .child(ui::checkbox(("grp-member-cb", i), checked, btn, false))
                    .child(ui::face(&face, 28., 8., 1.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child(agent.name))
                            .child(div().text_size(px(11.)).text_color(rgb(0x8a90a8)).truncate().child(format!("{} · {}", agent.subtitle, agent.location))),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(rows)
            .into_any_element()
    }

    fn render_direct_panel_body(
        &mut self,
        detail: &ConversationDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let btn = self.btn;
        let agent_id = detail.conversation.members.first().cloned().unwrap_or_default();
        let agent = self
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .cloned()
            .unwrap_or_else(|| crate::types::Agent {
                id: agent_id.clone(),
                name: self.global_name(&agent_id),
                ..Default::default()
            });
        let face = self.agent_face(&agent.id);
        let conv_id = detail.conversation.id.clone();
        let inline_ns = self.render_inline_native_sessions(&conv_id, &agent.id, window, cx);
        let saving = self.member_panel.saving;
        let picking = self.member_panel.picking_folder;
        let can_pick_folder = supports_desktop_only(cx);
        let cwd_hint = self.member_panel.cwd_hint.clone();
        let cwd_inp = self.member_panel.cwd_input.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(ui::face(&face, 36., 10., 1.5))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(agent.name.clone()))
                            .child(div().text_size(px(11.5)).text_color(rgb(0x666d8c)).truncate().child(agent.subtitle.clone()))
                            .child(div().text_size(px(11.)).text_color(rgb(0x8a90a8)).child(agent.location.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("原生会话"))
                    .child(inline_ns),
            )
            .when(agent.id != "albion-wsl", |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("工作文件夹"))
                        .when_some(cwd_inp.clone(), |d, inp| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(36.))
                                            .px(px(10.))
                                            .rounded(px(8.))
                                            .bg(rgba(0xffffff73))
                                            .border_1()
                                            .border_color(rgba(LINE))
                                            .flex()
                                            .items_center()
                                            .child(div().flex_1().min_w_0().child(Input::new(&inp).appearance(false).text_size(px(12.)))),
                                    )
                                    .when(can_pick_folder, |d| {
                                        d.child(
                                            panel_secondary_button("cwd-pick-btn", btn, if picking { "选择中…" } else { "选择…" }, saving || picking)
                                                .h(px(36.))
                                                .when(!saving && !picking, |d| {
                                                    d.on_click(cx.listener(|this, _, window, cx| {
                                                        this.pick_folder_for_panel_cwd(window, cx);
                                                    }))
                                                }),
                                        )
                                    }),
                            )
                        })
                        .when(!cwd_hint.is_empty(), |d| {
                            d.child(div().text_size(px(11.5)).text_color(rgb(0x9a6d28)).child(cwd_hint))
                        })
                        .child(
                            div()
                                .pt(px(2.))
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    panel_secondary_button("cwd-reset-btn", btn, "恢复默认", saving)
                                        .h(px(32.))
                                        .when(!saving, |d| {
                                            d.on_click(cx.listener(|this, _, window, cx| {
                                                this.save_session_cwd_cmd(None, window, cx);
                                            }))
                                        }),
                                )
                                .child(
                                    primary_button("cwd-save-btn", btn, if saving { "保存中…" } else { "保存" }, saving)
                                        .h(px(32.))
                                        .rounded(px(8.))
                                        .when(!saving, |d| {
                                            d.on_click(cx.listener(|this, _, window, cx| {
                                                let val = this
                                                    .member_panel
                                                    .cwd_input
                                                    .as_ref()
                                                    .map(|i| i.read(cx).value().trim().to_string())
                                                    .filter(|s| !s.is_empty());
                                                this.save_session_cwd_cmd(val, window, cx);
                                            }))
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .mt(px(4.))
                                .pt(px(14.))
                                .border_t_1()
                                .border_color(rgba(LINE))
                                .text_size(px(11.5))
                                .line_height(px(18.))
                                .text_color(rgb(0x8a90a8))
                                .child("换文件夹后，下一条消息在新文件夹里开新会话，旧会话可从上面接回。"),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{
        clamp_chars, compute_project_roster_change, diff_session_bindings, effort_label,
        model_providers, parse_spend_caps, selected_provider, should_disable_project_roster,
    };
    use crate::types::{ConversationDetail, Discussion, ModelOption, NativeSession, SessionBinding};

    #[test]
    fn clamp_chars_limits_by_unicode_char_count() {
        assert_eq!(clamp_chars("你好世界", 4), None);
        assert_eq!(clamp_chars("一二三四五", 4), Some("一二三四".into()));
    }

    #[test]
    fn roster_disabled_when_discussion_active_or_brain_live() {
        let mut live = HashMap::new();
        assert!(!should_disable_project_roster(None, &live, "g1"));

        let running = Discussion {
            id: "d1".into(),
            conversation_id: "g1".into(),
            status: "running".into(),
            ..Default::default()
        };
        assert!(should_disable_project_roster(Some(&running), &live, "g1"));
        assert!(!should_disable_project_roster(Some(&running), &live, "g2"));

        live.insert("g2".into(), 1);
        assert!(should_disable_project_roster(None, &live, "g2"));
    }

    #[test]
    fn deserialize_project_detail_with_seats_grants_and_caps() {
        let raw = r#"{
            "conversation": {"id":"g1","title":"同席","kind":"group","archived":false,"created_at":1,"updated_at":2,"members":["claude-win","codex-win"],"message_count":5,"preview":""},
            "messages": [],
            "discussions": [],
            "project": {"id":"p1","name":"tongxi","root":"\\\\?\\D:\\AI\\tongxi","summary_enabled":true,"created_at":1},
            "project_coordinator": {"agent":"claude-win","model":"claude-opus-4-6","effort":"high"},
            "project_grants": "允许提交并推送 main",
            "spend_cap": {"codex-win": 12.5},
            "permission_tier": "write",
            "project_accept": "ask",
            "project_agent_chats": [
                {"group_conversation_id":"g1","agent_id":"claude-win-brain","conversation_id":"c0","label":null,"name":"Leader","opened_by_coordinator":false},
                {"group_conversation_id":"g1","agent_id":"codex-win","conversation_id":"c1","label":null,"name":"Codex 1号","opened_by_coordinator":false},
                {"group_conversation_id":"g1","agent_id":"codex-win-2","conversation_id":"c2","label":"快手","name":"快手","opened_by_coordinator":false}
            ],
            "project_team_messages": [],
            "chat_questions": [],
            "sessions": []
        }"#;
        let detail: ConversationDetail = serde_json::from_str(raw).unwrap();
        assert_eq!(detail.project_grants, "允许提交并推送 main");
        assert_eq!(detail.permission_tier, "write");
        assert_eq!(detail.project_accept, "ask");
        assert_eq!(detail.spend_cap.get("codex-win"), Some(&12.5));
        assert_eq!(detail.project_coordinator.as_ref().unwrap().effort.as_deref(), Some("high"));
        assert_eq!(detail.project_agent_chats.len(), 3);
    }

    #[test]
    fn spend_cap_and_binding_diff_helpers() {
        let caps = parse_spend_caps(&[
            ("codex-win".into(), "10.5".into()),
            ("claude-win".into(), "  ".into()),
        ])
        .unwrap();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps.get("codex-win"), Some(&10.5));
        assert!(parse_spend_caps(&[("codex-win".into(), "0".into())]).is_err());
        assert!(parse_spend_caps(&[("codex-win".into(), "abc".into())]).is_err());

        let bindings = vec![
            SessionBinding {
                agent_id: "codex-win".into(),
                target: "member".into(),
                native_session_id: Some("old-1".into()),
                native_cwd: None,
                busy: false,
            },
            SessionBinding {
                agent_id: "claude-win".into(),
                target: "member".into(),
                native_session_id: None,
                native_cwd: None,
                busy: true,
            },
        ];
        let mut draft = HashMap::new();
        draft.insert("codex-win".into(), Some("new-2".into()));
        draft.insert("claude-win".into(), Some("ignored-because-busy".into()));
        let mut lists = HashMap::new();
        lists.insert(
            "codex-win".into(),
            vec![NativeSession {
                id: "new-2".into(),
                title: Some("S2".into()),
                cwd: Some(r"D:\AI\tongxi".into()),
                ..Default::default()
            }],
        );
        let diff = diff_session_bindings(&bindings, &draft, &lists);
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].agent_id, "codex-win");
        assert_eq!(diff[0].native_session_id.as_deref(), Some("new-2"));
        assert_eq!(diff[0].native_cwd.as_deref(), Some(r"D:\AI\tongxi"));
    }

    #[test]
    fn compute_project_roster_change_detects_removals_and_preserves_non_project_members() {
        let current = vec![
            "codex-win".to_string(),
            "hermes-win".to_string(),
            "albion-wsl".to_string(),
        ];
        // 未变更：返回 Ok(None)
        let same: HashSet<String> = ["codex-win", "hermes-win"].into_iter().map(String::from).collect();
        assert_eq!(compute_project_roster_change(&current, &same), Ok(None));

        // 移出 codex-win：返回 Ok(Some(["hermes-win", "albion-wsl"]))
        let removed: HashSet<String> = ["hermes-win"].into_iter().map(String::from).collect();
        assert_eq!(
            compute_project_roster_change(&current, &removed),
            Ok(Some(vec!["hermes-win".into(), "albion-wsl".into()]))
        );

        // 全部取消勾选：返回 Err
        let empty: HashSet<String> = HashSet::new();
        assert!(compute_project_roster_change(&current, &empty).is_err());
    }

    #[test]
    fn model_provider_grouping_matches_ts() {
        let models = vec![
            ModelOption {
                id: "m1".into(),
                name: "M1".into(),
                provider_id: Some("anthropic".into()),
                provider_name: Some("Anthropic".into()),
                efforts: vec!["high".into()],
                default_effort: None,
            },
            ModelOption {
                id: "m2".into(),
                name: "M2".into(),
                provider_id: Some("openai".into()),
                provider_name: None,
                efforts: vec![],
                default_effort: None,
            },
        ];
        let provs = model_providers(&models);
        assert_eq!(provs.len(), 2);
        assert_eq!(provs[0].name, "Anthropic");
        assert_eq!(provs[1].name, "Openai");
        assert_eq!(selected_provider(&models, Some("m2")), "openai");
        assert_eq!(effort_label("xhigh"), "很高");
        assert_eq!(effort_label("none"), "关闭");
        assert_eq!(effort_label("custom"), "custom");
    }
}
