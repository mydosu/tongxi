//! 弹窗族与会话菜单：src/main.ts (showCreate / showConversationActions / confirmDeleteConversation /
//! installConversationMenu / renderDiscussionControls / showModelSettings) + src/project_ui.ts (bindingDialog)
//! 的 GPUI 一比一迁移。

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    component::input::{Input, InputEvent, InputState, Textarea},
    prelude::FluentBuilder as _,
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    harness_key,
    inquiries::ld,
    member_panel::{
        clamp_chars, effort_label, model_providers, selected_provider, should_disable_project_roster,
    },
    motion::OverlayKind,
    native_sessions::{
        default_coordinator, format_session_when, is_brain, normalize_session_title, plain_path,
        short_session_id, PROJECT_AGENTS,
    },
    prefs,
    services_page::remember_pick,
    snapshot::base_agent,
    transport::{invoke, supports_desktop_only},
    types::{
        BindingChoice, ChatQuestion, Conversation, ConversationDetail, Discussion, Project, RoleChoice,
        RuntimeSnapshot,
    },
    ui::{self, icon, primary_button, text_button, ModalBackdropGuard, ACCENT2, INK, LINE},
    Filter, Hub, Screen,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewConvKind {
    Direct,
    Group,
}

impl NewConvKind {
    pub fn api_kind(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group => "group",
        }
    }
}

/// 从路径末段提取默认项目名称（project_ui.ts #project-root input 事件）。
pub fn folder_basename(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_string()
}

/// 校验新建会话表单输入并拼装 `create_conversation` 参数（Q-05：仅私聊/群聊）。
pub fn validate_and_build_create_args(
    kind: NewConvKind,
    title: &str,
    members: &[String],
) -> Result<Value, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("请填写会话名称".into());
    }
    if members.is_empty() {
        return Err("请至少选择一位成员".into());
    }
    if kind == NewConvKind::Direct && members.len() != 1 {
        return Err("私聊只能选择一位成员".into());
    }
    if kind == NewConvKind::Group && members.len() > 5 {
        return Err("普通群聊最多选择五位成员".into());
    }
    Ok(json!({
        "title": title,
        "kind": kind.api_kind(),
        "members": members,
    }))
}

/// 会话模型弹窗里的思考强度标签（G-054：`none|off` 显示为「关闭思考」）。
pub fn session_effort_label(value: &str) -> &str {
    match value {
        "none" | "off" => "关闭思考",
        _ => effort_label(value),
    }
}

/// 切模型或提供商后保留兼容的思考强度（G-054）。
pub fn retain_compatible_effort(current_effort: &str, new_efforts: &[String]) -> String {
    if !current_effort.is_empty() && new_efforts.iter().any(|e| e == current_effort) {
        current_effort.to_string()
    } else {
        String::new()
    }
}

const DEFAULT_EFFORTS: [&str; 9] = [
    "none", "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

const KEEP_SESSION_LABEL: &str = "沿用现有会话（没有就新建）";

/// 绑定项目弹窗内「各成员的会话」单行草稿（G-019）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingPickerRow {
    pub row_key: String,
    pub agent_id: String,
    pub is_seat: bool,
    pub native_session_id: Option<String>,
    pub native_cwd: Option<String>,
    /// 用户在下拉里选过；没选的行提交时不动，沿用群现有会话（换项目时主脑会话是带过来的）。
    pub picked: bool,
}

/// 初始化或重排绑定项目弹窗的原生会话挑选行（保留同一成员已添的额外平行会话行）。
pub fn rebuild_binding_picker_rows(
    existing: &[BindingPickerRow],
    members: &[String],
    coordinator: &str,
    next_seq: &mut usize,
) -> Vec<BindingPickerRow> {
    let mut base_rows: Vec<BindingPickerRow> = Vec::new();
    if !coordinator.is_empty() {
        let brain_id = format!("{coordinator}-brain");
        let prev = existing
            .iter()
            .find(|r| !r.is_seat && r.agent_id == brain_id);
        let key = prev.map(|r| r.row_key.clone()).unwrap_or_else(|| {
            *next_seq += 1;
            format!("row-{}", *next_seq)
        });
        base_rows.push(BindingPickerRow {
            row_key: key,
            agent_id: brain_id,
            is_seat: false,
            native_session_id: prev.and_then(|r| r.native_session_id.clone()),
            native_cwd: prev.and_then(|r| r.native_cwd.clone()),
            picked: prev.is_some_and(|r| r.picked),
        });
    }
    for m in members {
        let prev = existing.iter().find(|r| !r.is_seat && &r.agent_id == m);
        let key = prev.map(|r| r.row_key.clone()).unwrap_or_else(|| {
            *next_seq += 1;
            format!("row-{}", *next_seq)
        });
        base_rows.push(BindingPickerRow {
            row_key: key,
            agent_id: m.clone(),
            is_seat: false,
            native_session_id: prev.and_then(|r| r.native_session_id.clone()),
            native_cwd: prev.and_then(|r| r.native_cwd.clone()),
            picked: prev.is_some_and(|r| r.picked),
        });
    }

    let extra_seats: Vec<BindingPickerRow> = existing
        .iter()
        .filter(|r| r.is_seat && members.contains(&r.agent_id))
        .cloned()
        .collect();

    let mut out = Vec::with_capacity(base_rows.len() + extra_seats.len());
    for row in base_rows {
        let aid = row.agent_id.clone();
        let is_mem = !is_brain(&aid);
        out.push(row);
        if is_mem {
            for s in &extra_seats {
                if s.agent_id == aid {
                    out.push(s.clone());
                }
            }
        }
    }
    out
}

/// 在指定成员行之后插入一个额外平行会话（同一成员最多 3 个额外席位，即最多 4 个平行会话）。
pub fn insert_extra_seat_row(rows: &mut Vec<BindingPickerRow>, after_key: &str, next_seq: &mut usize) -> bool {
    let Some(idx) = rows.iter().position(|r| r.row_key == after_key) else {
        return false;
    };
    let agent = rows[idx].agent_id.clone();
    if is_brain(&agent) {
        return false;
    }
    let extra_count = rows
        .iter()
        .filter(|r| r.is_seat && r.agent_id == agent)
        .count();
    if extra_count >= 3 {
        return false;
    }
    let mut at = idx + 1;
    while at < rows.len() && rows[at].is_seat && rows[at].agent_id == agent {
        at += 1;
    }
    *next_seq += 1;
    rows.insert(
        at,
        BindingPickerRow {
            row_key: format!("row-{}", *next_seq),
            agent_id: agent,
            is_seat: true,
            native_session_id: None,
            native_cwd: None,
            picked: false,
        },
    );
    true
}

/// 白玻璃浮层次按钮（theme.css .secondary，G-067）。
fn modal_secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(34.))
        .px(px(14.))
        .rounded(px(9.))
        .bg(rgba(0xffffff8c))
        .border_1()
        .border_color(rgba(LINE))
        .shadow(vec![BoxShadow {
            color: rgba(0x464a8214).into(),
            offset: point(px(0.), px(2.)),
            blur_radius: crate::ui::css_blur(6.),
            spread_radius: px(0.),
            inset: false,
        }])
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0x4a5275))
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffe6))))
        .child(label.into())
}

/// 弹窗带前缀/后缀 SVG 图标的主按钮（对齐 theme.css .primary + icon）。
fn modal_primary_icon_button(
    id: impl Into<ElementId>,
    btn: Hsla,
    glyph: &'static str,
    label: impl Into<SharedString>,
    disabled: bool,
) -> Stateful<Div> {
    let mut hover_bg = btn;
    hover_bg.l = (hover_bg.l * 0.94).clamp(0.0, 1.0);
    let icon_after = glyph == "arrow";
    let ic = icon(glyph, 14., white());
    let txt = label.into();
    div()
        .id(id)
        .h(px(34.))
        .px(px(16.))
        .rounded(px(9.))
        .bg(btn)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(white())
        .when(disabled, |d| d.opacity(0.42))
        .when(!disabled, |d| d.cursor_pointer().hover(move |d| d.bg(hover_bg)))
        .when(!icon_after, |d| d.child(icon(glyph, 14., white())))
        .child(txt)
        .when(icon_after, |d| d.child(ic))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscussionPrefs {
    pub participants: Vec<String>,
    pub rounds: u32,
}

impl Default for DiscussionPrefs {
    fn default() -> Self {
        Self {
            participants: Vec::new(),
            rounds: 1,
        }
    }
}

pub fn load_discussion_prefs(conv_id: &str, room_members: &[String]) -> DiscussionPrefs {
    let raw = prefs::get(&format!("hub.discussion.{conv_id}")).unwrap_or_default();
    let parsed: DiscussionPrefs = serde_json::from_str(&raw).unwrap_or_default();
    let participants = if parsed.participants.is_empty() && raw.is_empty() {
        room_members
            .iter()
            .filter(|id| id.as_str() != "albion-wsl")
            .cloned()
            .collect()
    } else {
        room_members
            .iter()
            .filter(|id| parsed.participants.contains(id))
            .cloned()
            .collect()
    };
    let rounds = if matches!(parsed.rounds, 1 | 2 | 3) {
        parsed.rounds
    } else {
        1
    };
    DiscussionPrefs {
        participants,
        rounds,
    }
}

pub fn save_discussion_prefs(conv_id: &str, prefs_val: &DiscussionPrefs) {
    if let Ok(json) = serde_json::to_string(prefs_val) {
        prefs::set(&format!("hub.discussion.{conv_id}"), &json);
    }
}

pub fn discussion_busy(job: Option<&Discussion>) -> bool {
    job.is_some_and(|d| matches!(d.status.as_str(), "running" | "cancelling"))
}

pub struct NewConversationModal {
    pub kind: NewConvKind,
    pub title_input: Entity<InputState>,
    pub _title_sub: Subscription,
    pub selected_members: HashSet<String>,
    pub busy: bool,
    pub error: String,
}

pub struct ProjectBindingModal {
    pub conversation_id: String,
    pub members: Vec<String>,
    pub current_project: Option<Project>,
    pub projects: Vec<Project>,
    pub selected_project_id: Option<String>,
    pub project_dropdown_open: bool,
    pub project_name_input: Entity<InputState>,
    pub project_root_input: Entity<InputState>,
    pub _root_sub: Subscription,
    pub _name_sub: Subscription,
    pub coordinator: String,
    pub coordinator_dropdown_open: bool,
    pub saved_coordinator: Option<RoleChoice>,
    pub picker_rows: Vec<BindingPickerRow>,
    pub row_seq: usize,
    pub open_picker_dd: Option<String>,
    pub opened_seats: HashMap<String, Vec<String>>,
    pub summary_enabled: bool,
    pub release_armed: bool,
    pub picking_folder: bool,
    pub folder_hint: String,
    pub busy: bool,
    pub error: String,
}

pub struct ConversationActionsModal {
    pub conversation: Conversation,
    pub has_project: bool,
    pub project_name: String,
    pub summary_enabled: bool,
    pub title_input: Entity<InputState>,
    pub _title_sub: Subscription,
    pub busy: bool,
    pub error: String,
}

pub struct DeleteConfirmModal {
    pub conversation: Conversation,
    pub busy: bool,
    pub error: String,
}

pub struct GroupDiscussionModal {
    pub conversation_id: String,
    pub members: Vec<String>,
    pub participants: HashSet<String>,
    pub rounds: u32,
    pub rounds_open: bool,
    pub discussion: Option<Discussion>,
    pub connecting: bool,
    pub busy: bool,
    pub error: String,
}

pub struct SessionModelModal {
    pub conversation_id: String,
    pub members: Vec<String>,
    pub archived: bool,
    pub agent_id: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub open_dropdown: Option<String>,
    pub connecting: bool,
    pub busy: bool,
    pub error: String,
}

pub struct ConversationContextMenu {
    pub conversation: Conversation,
    pub position: Point<Pixels>,
}

pub enum ActiveDialog {
    NewConversation(NewConversationModal),
    ProjectBinding(ProjectBindingModal),
    ConversationActions(ConversationActionsModal),
    DeleteConfirm(DeleteConfirmModal),
    GroupDiscussion(GroupDiscussionModal),
    SessionModel(SessionModelModal),
}

#[derive(Default)]
pub struct DialogsState {
    pub active: Option<ActiveDialog>,
    pub context_menu: Option<ConversationContextMenu>,
    pub modal_guard: ModalBackdropGuard,
}

impl Hub {
    // ---------- 公共入口（暴露给 sidebar.rs 及 #27 team.rs / chat.rs） ----------

    pub fn open_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_conversation_with_kind(NewConvKind::Group, window, cx);
    }

    pub fn open_new_conversation_with_kind(
        &mut self,
        kind: NewConvKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如：框架开发 / 今天的想法"));
        let title_sub = cx.subscribe_in(&title_input, window, |this, inp, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    let val = inp.read(cx).value().to_string();
                    if let Some(clamped) = clamp_chars(&val, 80) {
                        inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.submit_new_conversation(window, cx);
                }
                _ => {}
            }
        });
        title_input.update(cx, |s, cx| s.focus(window, cx));

        let selected_members = Self::default_members_for_kind(kind);

        self.dialogs.active = Some(ActiveDialog::NewConversation(NewConversationModal {
            kind,
            title_input,
            _title_sub: title_sub,
            selected_members,
            busy: false,
            error: String::new(),
        }));
        cx.notify();
    }

    fn default_members_for_kind(kind: NewConvKind) -> HashSet<String> {
        match kind {
            NewConvKind::Direct => ["codex-win"].into_iter().map(String::from).collect(),
            NewConvKind::Group => ["hermes-win", "codex-win", "dsh-win"]
                .into_iter()
                .map(String::from)
                .collect(),
        }
    }

    pub fn open_project_binding(
        &mut self,
        conv_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        self.close_member_panel(cx);
        let detail_opt = self
            .detail
            .as_ref()
            .filter(|d| d.conversation.id == conv_id)
            .cloned()
            .or_else(|| {
                self.member_panel
                    .detail
                    .as_ref()
                    .filter(|d| d.conversation.id == conv_id)
                    .cloned()
            });

        let current_project = detail_opt.as_ref().and_then(|d| d.project.clone());
        let saved_coordinator = detail_opt
            .as_ref()
            .and_then(|d| d.project_coordinator.clone());
        let members: Vec<String> = detail_opt
            .as_ref()
            .map(|d| {
                d.conversation
                    .members
                    .iter()
                    .filter(|id| PROJECT_AGENTS.contains(&id.as_str()))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let coordinator = default_coordinator(
            &members,
            saved_coordinator.as_ref().map(|c| c.agent.as_str()),
        );
        for id in &members {
            self.load_native_sessions_for(id.clone(), None, false, cx);
        }
        let mut row_seq = 0usize;
        let picker_rows = rebuild_binding_picker_rows(&[], &members, &coordinator, &mut row_seq);
        let summary_enabled = current_project.as_ref().is_some_and(|p| p.summary_enabled);
        let selected_project_id = current_project.as_ref().map(|p| p.id.clone());

        let project_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如：个人工具箱"));
        let project_root_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("点「选择…」挑一个文件夹，或粘贴路径"));
        let pname_sub = project_name_input.clone();
        let root_sub = cx.subscribe_in(&project_root_input, window, move |_, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) && pname_sub.read(cx).value().trim().is_empty() {
                let base = folder_basename(&state.read(cx).value());
                if !base.is_empty() {
                    let clamped = clamp_chars(&base, 80).unwrap_or(base);
                    pname_sub.update(cx, |s, cx| s.set_value(clamped, window, cx));
                }
            }
        });
        let name_sub = cx.subscribe_in(&project_name_input, window, |_, inp, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let val = inp.read(cx).value().to_string();
                if let Some(clamped) = clamp_chars(&val, 80) {
                    inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                }
            }
        });

        self.dialogs.active = Some(ActiveDialog::ProjectBinding(ProjectBindingModal {
            conversation_id: conv_id.clone(),
            members,
            current_project,
            projects: Vec::new(),
            selected_project_id,
            project_dropdown_open: false,
            project_name_input,
            project_root_input,
            _root_sub: root_sub,
            _name_sub: name_sub,
            coordinator,
            coordinator_dropdown_open: false,
            saved_coordinator,
            picker_rows,
            row_seq,
            open_picker_dd: None,
            opened_seats: HashMap::new(),
            summary_enabled,
            release_armed: false,
            picking_folder: false,
            folder_hint: String::new(),
            busy: false,
            error: String::new(),
        }));
        cx.notify();

        let proj_task = invoke::<Vec<Project>>(cx, "list_projects", json!({}));
        let detail_task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": conv_id }));
        cx.spawn(async move |this, cx| {
            let (projs, det) = (proj_task.await, detail_task.await);
            let _ = this.update(cx, |this, cx| {
                let mut to_load: Vec<String> = Vec::new();
                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                    if m.conversation_id == conv_id {
                        if let Ok(list) = projs {
                            m.projects = list;
                        }
                        if let Ok(d) = det {
                            m.members = d
                                .conversation
                                .members
                                .iter()
                                .filter(|id| PROJECT_AGENTS.contains(&id.as_str()))
                                .cloned()
                                .collect();
                            to_load = m.members.clone();
                            m.current_project = d.project.clone();
                            m.saved_coordinator = d.project_coordinator.clone();
                            if m.selected_project_id.is_none() {
                                m.selected_project_id = d.project.as_ref().map(|p| p.id.clone());
                            }
                            if let Some(p) = &d.project {
                                m.summary_enabled = p.summary_enabled;
                            }
                            m.coordinator = default_coordinator(
                                &m.members,
                                m.saved_coordinator.as_ref().map(|c| c.agent.as_str()),
                            );
                            m.picker_rows = rebuild_binding_picker_rows(
                                &m.picker_rows,
                                &m.members,
                                &m.coordinator,
                                &mut m.row_seq,
                            );
                        }
                        cx.notify();
                    }
                }
                for id in to_load {
                    this.load_native_sessions_for(id, None, false, cx);
                }
            });
        })
        .detach();
    }

    pub fn open_conversation_menu(
        &mut self,
        conv_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let conv = self
            .conversations
            .iter()
            .find(|c| c.id == conv_id)
            .cloned()
            .or_else(|| {
                self.detail
                    .as_ref()
                    .filter(|d| d.conversation.id == conv_id)
                    .map(|d| d.conversation.clone())
            });
        let Some(conversation) = conv else { return };
        let detail = self
            .detail
            .as_ref()
            .filter(|d| d.conversation.id == conv_id);
        let has_project = detail.is_some_and(|d| d.project.is_some())
            || self.projects.contains_key(&conv_id);
        let project_name = detail
            .and_then(|d| d.project.as_ref())
            .map(|p| p.name.clone())
            .or_else(|| self.projects.get(&conv_id).cloned())
            .unwrap_or_default();
        let summary_enabled = detail
            .and_then(|d| d.project.as_ref())
            .is_some_and(|p| p.summary_enabled);
        let initial_title = conversation.title.clone();
        let title_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("会话名称");
            s.set_value(initial_title, window, cx);
            s
        });
        let title_sub = cx.subscribe_in(&title_input, window, |this, inp, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    let val = inp.read(cx).value().to_string();
                    if let Some(clamped) = clamp_chars(&val, 80) {
                        inp.update(cx, |s, cx| s.set_value(clamped, window, cx));
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.submit_rename_from_actions(window, cx);
                }
                _ => {}
            }
        });
        self.dialogs.active = Some(ActiveDialog::ConversationActions(ConversationActionsModal {
            conversation,
            has_project,
            project_name,
            summary_enabled,
            title_input,
            _title_sub: title_sub,
            busy: false,
            error: String::new(),
        }));
        cx.notify();
    }

    pub fn open_conversation_context_menu(
        &mut self,
        conv_id: String,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(conversation) = self.conversations.iter().find(|c| c.id == conv_id).cloned() else {
            return;
        };
        self.dialogs.context_menu = Some(ConversationContextMenu {
            conversation,
            position,
        });
        cx.notify();
    }

    pub fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.dialogs.context_menu.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_delete_confirm(&mut self, conv_id: String, cx: &mut Context<Self>) {
        self.close_context_menu(cx);
        let conv = self
            .conversations
            .iter()
            .find(|c| c.id == conv_id)
            .cloned()
            .or_else(|| {
                self.detail
                    .as_ref()
                    .filter(|d| d.conversation.id == conv_id)
                    .map(|d| d.conversation.clone())
            });
        let Some(conversation) = conv else { return };
        self.dialogs.active = Some(ActiveDialog::DeleteConfirm(DeleteConfirmModal {
            conversation,
            busy: false,
            error: String::new(),
        }));
        cx.notify();
    }

    pub fn open_group_discussion_modal(
        &mut self,
        conv_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let detail = self
            .detail
            .as_ref()
            .filter(|d| d.conversation.id == conv_id)
            .cloned();
        let members = detail
            .as_ref()
            .map(|d| d.conversation.members.clone())
            .or_else(|| {
                self.conversations
                    .iter()
                    .find(|c| c.id == conv_id)
                    .map(|c| c.members.clone())
            })
            .unwrap_or_default();
        let gp = load_discussion_prefs(&conv_id, &members);
        let disc = detail.as_ref().and_then(|d| d.discussions.first().cloned());

        self.dialogs.active = Some(ActiveDialog::GroupDiscussion(GroupDiscussionModal {
            conversation_id: conv_id.clone(),
            members,
            participants: gp.participants.into_iter().collect(),
            rounds: gp.rounds,
            rounds_open: false,
            discussion: disc,
            connecting: false,
            busy: false,
            error: String::new(),
        }));
        cx.notify();

        let task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": conv_id }));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(d) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                        if m.conversation_id == conv_id {
                            m.members = d.conversation.members.clone();
                            let gp = load_discussion_prefs(&conv_id, &m.members);
                            m.participants = gp.participants.into_iter().collect();
                            m.rounds = gp.rounds;
                            m.discussion = d.discussions.into_iter().next();
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }

    pub fn open_session_model_modal(
        &mut self,
        conv_id: String,
        agent_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let Some(d) = self.detail.as_ref().filter(|d| d.conversation.id == conv_id).cloned() else {
            return;
        };
        if d.project.is_some() {
            self.open_member_panel(conv_id, window, cx);
            return;
        }
        let chosen_agent = agent_id
            .filter(|a| d.conversation.members.contains(a))
            .or_else(|| d.conversation.members.first().cloned())
            .unwrap_or_default();
        let sess = d.sessions.iter().find(|s| s.agent_id == chosen_agent);
        let model = sess.and_then(|s| s.model.clone()).unwrap_or_default();
        let effort = sess.and_then(|s| s.reasoning_effort.clone()).unwrap_or_default();
        let models = self
            .runtimes
            .get(&chosen_agent)
            .map(|r| r.models.clone())
            .unwrap_or_default();
        let inherited = self
            .runtimes
            .get(&chosen_agent)
            .and_then(|r| r.default_model.clone());
        let provider = selected_provider(
            &models,
            if model.is_empty() {
                inherited.as_deref()
            } else {
                Some(&model)
            },
        );
        self.dialogs.active = Some(ActiveDialog::SessionModel(SessionModelModal {
            conversation_id: conv_id,
            members: d.conversation.members,
            archived: d.conversation.archived,
            agent_id: chosen_agent,
            provider,
            model,
            effort,
            open_dropdown: None,
            connecting: false,
            busy: false,
            error: String::new(),
        }));
        cx.notify();
    }

    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialogs.active = None;
        self.dialogs.modal_guard.clear();
        self.motion.close_overlay("dialog-modal");
        cx.notify();
    }

    /// 弹窗改了群聊讨论偏好后，同步刷新当前打开的 chat 状态，使内嵌讨论面板与胶囊文案保持一致。
    pub fn sync_chat_discussion_from_prefs(&mut self, conv_id: &str) {
        let Some(chat) = self.chat.as_mut().filter(|c| c.conversation == conv_id) else {
            return;
        };
        let members = self
            .detail
            .as_ref()
            .filter(|d| d.conversation.id == conv_id)
            .map(|d| d.conversation.members.clone())
            .unwrap_or_default();
        let gp = load_discussion_prefs(conv_id, &members);
        chat.participants = gp.participants;
        chat.rounds = gp.rounds as i64;
    }

    // ---------- 后端动作 ----------

    pub fn toggle_archive_conversation(
        &mut self,
        conv: Conversation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let id = conv.id.clone();
        let next_archived = !conv.archived;
        let task = invoke::<Conversation>(
            cx,
            "archive_conversation",
            json!({ "id": id, "archived": next_archived }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(_) => {
                    this.toast(
                        if next_archived { "会话已归档" } else { "会话已恢复" },
                        false,
                        cx,
                    );
                    this.refresh_list(false, window, cx);
                    if this.selected.as_deref() == Some(&id) {
                        this.select_conversation(id, window, cx);
                    }
                }
                Err(e) => this.toast(e, true, cx),
            });
        })
        .detach();
    }

    fn submit_new_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveDialog::NewConversation(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.busy {
            return;
        }
        let kind = m.kind;
        let title = m.title_input.read(cx).value().to_string();
        let members: Vec<String> = self
            .agents
            .iter()
            .map(|a| a.id.clone())
            .filter(|id| m.selected_members.contains(id))
            .collect();

        let args = match validate_and_build_create_args(kind, &title, &members) {
            Ok(v) => v,
            Err(e) => {
                m.error = e;
                cx.notify();
                return;
            }
        };

        m.busy = true;
        m.error.clear();
        cx.notify();

        let task = invoke::<Conversation>(cx, "create_conversation", args);
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(conv) => {
                    this.close_dialog(cx);
                    this.archived_filter = false;
                    this.filter = Filter::All;
                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    this.refresh_list(false, window, cx);
                    this.select_conversation(conv.id, window, cx);
                    this.toast("新的会话已创建", false, cx);
                }
                Err(e) => {
                    let msg = ui::relabel(&e, &this.leader);
                    if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = msg;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_folder_for_binding_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !supports_desktop_only(cx) {
            return;
        }
        let Some(ActiveDialog::ProjectBinding(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.picking_folder || m.busy {
            return;
        }
        m.picking_folder = true;
        let start = Some(m.project_root_input.read(cx).value().trim().to_string())
            .filter(|s| !s.is_empty());
        cx.notify();

        let task = invoke::<Option<String>>(
            cx,
            "pick_folder",
            json!({ "title": "选择项目目录", "start": start }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let leader = this.leader.clone();
                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                    m.picking_folder = false;
                    match res {
                        Ok(Some(path)) => {
                            m.folder_hint.clear();
                            m.project_root_input.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
                            if m.project_name_input.read(cx).value().trim().is_empty() {
                                let base = folder_basename(&path);
                                if !base.is_empty() {
                                    let clamped = clamp_chars(&base, 80).unwrap_or(base);
                                    m.project_name_input.update(cx, |s, cx| s.set_value(clamped, window, cx));
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            m.folder_hint = ui::relabel(&e, &leader);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_member_from_binding_modal(&mut self, base: String, cx: &mut Context<Self>) {
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{}", harness_key(&base)), json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(snap) => {
                    let name = this.global_name(&base);
                    this.adopt_runtime(&base, snap, cx);
                    this.load_native_sessions_for(base, None, true, cx);
                    this.toast(format!("{name} 已连接"), false, cx);
                    cx.notify();
                }
                Err(e) => {
                    remember_pick(&base, true);
                    this.toast(ui::relabel(&e, &this.leader), true, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn submit_project_binding(&mut self, unbind: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveDialog::ProjectBinding(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.busy {
            return;
        }
        let cid = m.conversation_id.clone();
        let selected_pid = m.selected_project_id.clone();
        let pname = m.project_name_input.read(cx).value().trim().to_string();
        let proot = m.project_root_input.read(cx).value().trim().to_string();
        let summary_enabled = m.summary_enabled;
        let coordinator = m.coordinator.clone();
        let saved_coord = m.saved_coordinator.clone();
        let had_members = !m.members.is_empty();
        let choosing_new_or_different =
            m.current_project.as_ref().is_none_or(|cp| selected_pid.as_deref() != Some(cp.id.as_str()));
        let picker_rows = m.picker_rows.clone();
        let existing_opened = m.opened_seats.clone();

        if !unbind && selected_pid.is_none() && (pname.is_empty() || proot.is_empty()) {
            m.error = "请填写项目名称和项目目录".into();
            cx.notify();
            return;
        }

        m.busy = true;
        m.error.clear();
        cx.notify();

        let reg_task = if !unbind && selected_pid.is_none() {
            Some(invoke::<Project>(
                cx,
                "register_project",
                json!({ "name": pname, "root": proot }),
            ))
        } else {
            None
        };

        cx.spawn_in(window, async move |this, cx| {
            enum BindOutcome {
                Ok,
                PartialSessionErr(String, HashMap<String, Vec<String>>),
                Err(String),
            }
            let outcome: BindOutcome = async {
                let project_id = if unbind {
                    None
                } else if let Some(pid) = selected_pid {
                    Some(pid)
                } else if let Some(rt) = reg_task {
                    match rt.await {
                        Ok(p) => Some(p.id),
                        Err(e) => return BindOutcome::Err(e),
                    }
                } else {
                    None
                };

                let bind_fut = match this.update(cx, |_, cx| {
                    invoke::<()>(
                        cx,
                        "bind_project",
                        json!({ "conversationId": cid, "projectId": project_id }),
                    )
                }) {
                    Ok(t) => t,
                    Err(_) => return BindOutcome::Err("窗口已关闭".into()),
                };
                if let Err(e) = bind_fut.await {
                    return BindOutcome::Err(e);
                }

                if let Some(pid) = project_id {
                    let sum_fut = match this.update(cx, |_, cx| {
                        invoke::<Project>(
                            cx,
                            "set_project_summary",
                            json!({ "projectId": pid, "enabled": summary_enabled }),
                        )
                    }) {
                        Ok(t) => t,
                        Err(_) => return BindOutcome::Err("窗口已关闭".into()),
                    };
                    if let Err(e) = sum_fut.await {
                        return BindOutcome::Err(e);
                    }

                    if choosing_new_or_different && had_members {
                        let mut opened = existing_opened;
                        let session_res: Result<(), String> = async {
                            if !coordinator.is_empty() {
                                let same = saved_coord.as_ref().is_some_and(|c| c.agent == coordinator);
                                let choice = RoleChoice {
                                    agent: coordinator,
                                    model: if same { saved_coord.as_ref().and_then(|c| c.model.clone()) } else { None },
                                    effort: if same { saved_coord.as_ref().and_then(|c| c.effort.clone()) } else { None },
                                };
                                this.update(cx, |_, cx| {
                                    invoke::<ConversationDetail>(
                                        cx,
                                        "set_project_coordinator",
                                        json!({ "conversationId": cid, "coordinator": choice }),
                                    )
                                })
                                .map_err(|_| "窗口已关闭".to_string())?
                                .await?;
                            }

                            let mut bindings: Vec<BindingChoice> = Vec::with_capacity(picker_rows.len());
                            let mut used: HashMap<String, usize> = HashMap::new();
                            for row in &picker_rows {
                                let agent_id = if row.is_seat {
                                    let idx = used.get(&row.agent_id).copied().unwrap_or(0);
                                    used.insert(row.agent_id.clone(), idx + 1);
                                    let existing_id = opened
                                        .get(&row.agent_id)
                                        .and_then(|pool| pool.get(idx))
                                        .cloned();
                                    if let Some(sid) = existing_id {
                                        sid
                                    } else {
                                        let aid = row.agent_id.clone();
                                        let sid = this
                                            .update(cx, |_, cx| {
                                                invoke::<String>(
                                                    cx,
                                                    "add_project_seat",
                                                    json!({
                                                        "conversationId": cid,
                                                        "agentId": aid,
                                                        "label": Value::Null,
                                                    }),
                                                )
                                            })
                                            .map_err(|_| "窗口已关闭".to_string())?
                                            .await?;
                                        opened.entry(row.agent_id.clone()).or_default().push(sid.clone());
                                        sid
                                    }
                                } else {
                                    row.agent_id.clone()
                                };
                                // 没选过的行不提交：提交空会话会把换项目带过来的主脑会话清掉。
                                if row.picked {
                                    bindings.push(BindingChoice {
                                        agent_id,
                                        target: "member".into(),
                                        native_session_id: row.native_session_id.clone(),
                                        native_cwd: row.native_cwd.clone(),
                                    });
                                }
                            }

                            this.update(cx, |_, cx| {
                                invoke::<Vec<crate::types::SessionBinding>>(
                                    cx,
                                    "bind_project_sessions",
                                    json!({ "conversationId": cid, "bindings": bindings }),
                                )
                            })
                            .map_err(|_| "窗口已关闭".to_string())?
                            .await?;
                            Ok(())
                        }
                        .await;
                        if let Err(e) = session_res {
                            return BindOutcome::PartialSessionErr(e, opened);
                        }
                    }
                }
                BindOutcome::Ok
            }
            .await;

            let _ = this.update_in(cx, |this, window, cx| match outcome {
                BindOutcome::Ok => {
                    this.close_dialog(cx);
                    this.refresh_list(false, window, cx);
                    if this.selected.as_deref() == Some(&cid) && this.screen == Screen::Chat {
                        this.select_conversation(cid.clone(), window, cx);
                    }
                    if this.member_panel.open && this.member_panel.conversation_id == cid {
                        this.open_member_panel(cid, window, cx);
                    }
                    this.toast("项目绑定已更新", false, cx);
                }
                BindOutcome::PartialSessionErr(e, opened) => {
                    // 项目已经绑上：刷新背后的界面，弹窗留着改完再保存（重复绑定无副作用）。
                    this.refresh_list(false, window, cx);
                    if this.selected.as_deref() == Some(&cid) && this.screen == Screen::Chat {
                        this.select_conversation(cid.clone(), window, cx);
                    }
                    let msg = ui::relabel(&format!("项目已绑定，但会话绑定未完成：{e}"), &this.leader);
                    if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                        m.opened_seats = opened;
                        m.busy = false;
                        m.error = msg;
                    }
                    cx.notify();
                }
                BindOutcome::Err(e) => {
                    let msg = ui::relabel(&e, &this.leader);
                    if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = msg;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn release_selected_project_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveDialog::ProjectBinding(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        let Some(pid) = m.selected_project_id.clone() else {
            return;
        };
        if !m.release_armed {
            m.release_armed = true;
            cx.notify();
            return;
        }
        let released = m.projects.iter().find(|p| p.id == pid).cloned();
        m.busy = true;
        m.error.clear();
        cx.notify();

        let task = invoke::<Vec<Project>>(cx, "release_project", json!({ "projectId": pid }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let leader = this.leader.clone();
                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                    m.busy = false;
                    m.release_armed = false;
                    match res {
                        Ok(list) => {
                            m.projects = list;
                            m.selected_project_id = None;
                            m.summary_enabled = false;
                            if let Some(rel) = released {
                                let root = plain_path(&rel.root).to_string();
                                m.project_root_input.update(cx, |s, cx| s.set_value(root, window, cx));
                            }
                            m.error.clear();
                            m.project_name_input.update(cx, |s, cx| s.focus(window, cx));
                        }
                        Err(e) => m.error = ui::relabel(&e, &leader),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn submit_rename_from_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveDialog::ConversationActions(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.busy {
            return;
        }
        let title = m.title_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            m.error = "会话名称不能为空".into();
            cx.notify();
            return;
        }
        let cid = m.conversation.id.clone();
        m.busy = true;
        m.error.clear();
        cx.notify();

        let task = invoke::<Conversation>(cx, "rename_conversation", json!({ "id": cid, "title": title }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(_) => {
                    this.close_dialog(cx);
                    this.refresh_list(false, window, cx);
                    if this.selected.as_deref() == Some(&cid) && this.screen == Screen::Chat {
                        this.select_conversation(cid, window, cx);
                    }
                    this.toast("会话名称已更新", false, cx);
                }
                Err(e) => {
                    let msg = ui::relabel(&e, &this.leader);
                    if let Some(ActiveDialog::ConversationActions(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = msg;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn confirm_delete_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveDialog::DeleteConfirm(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.busy {
            return;
        }
        let cid = m.conversation.id.clone();
        m.busy = true;
        m.error.clear();
        cx.notify();

        let task = invoke::<()>(cx, "delete_conversation", json!({ "id": cid }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(()) => {
                    prefs::remove(&format!("hub.draft.{cid}"));
                    this.close_dialog(cx);
                    if this.member_panel.conversation_id == cid {
                        this.close_member_panel(cx);
                    }
                    if this.selected.as_deref() == Some(&cid) {
                        this.detail = None;
                        this.room = None;
                        this.selected = None;
                        prefs::remove("hub.selected");
                        let next_id = this
                            .conversations
                            .iter()
                            .find(|c| c.id != cid)
                            .map(|c| c.id.clone());
                        this.refresh_list(false, window, cx);
                        if let Some(nid) = next_id {
                            this.select_conversation(nid, window, cx);
                        }
                    } else {
                        this.refresh_list(false, window, cx);
                    }
                    this.toast("会话已删除", false, cx);
                }
                Err(e) => {
                    let msg = ui::relabel(&e, &this.leader);
                    if msg.contains("会话不存在") {
                        this.close_dialog(cx);
                        this.refresh_list(false, window, cx);
                        this.toast("会话已不存在，已从列表移除", false, cx);
                        return;
                    }
                    if let Some(ActiveDialog::DeleteConfirm(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = msg.clone();
                    }
                    this.toast(msg, true, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn connect_discussion_members_cmd(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveDialog::GroupDiscussion(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.connecting {
            return;
        }
        let targets: Vec<String> = m
            .members
            .iter()
            .filter(|id| m.participants.contains(*id))
            .filter(|id| {
                self.runtimes
                    .get(*id)
                    .is_none_or(|r| r.connection != "connected")
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            return;
        }
        m.connecting = true;
        m.error.clear();
        cx.notify();

        let tasks: Vec<_> = targets
            .into_iter()
            .map(|id| {
                let t = invoke::<RuntimeSnapshot>(cx, format!("connect_{}", harness_key(&id)), json!({}));
                (id, t)
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let mut failed: Vec<(String, String)> = Vec::new();
            for (id, t) in tasks {
                match t.await {
                    Ok(snap) => {
                        let _ = this.update(cx, |this, cx| {
                            this.adopt_runtime(&id, snap, cx);
                        });
                    }
                    Err(e) => failed.push((id, e)),
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some((_first_id, first_err)) = failed.first() {
                    for (id, _) in &failed {
                        remember_pick(id, true);
                    }
                    this.toast(ui::relabel(first_err, &this.leader), true, cx);
                }
                if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                    m.connecting = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_discussion_cmd(&mut self, cx: &mut Context<Self>) {
        let Some(ActiveDialog::GroupDiscussion(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        let Some(disc_id) = m
            .discussion
            .as_ref()
            .filter(|d| discussion_busy(Some(d)))
            .map(|d| d.id.clone())
        else {
            return;
        };
        m.busy = true;
        cx.notify();
        let task = invoke::<Discussion>(cx, "cancel_discussion", json!({ "id": disc_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let leader = this.leader.clone();
                if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                    m.busy = false;
                    match res {
                        Ok(d) => {
                            m.discussion = Some(d.clone());
                            this.adopt_discussion(d, cx);
                        }
                        Err(e) => m.error = ui::relabel(&e, &leader),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_session_model_cmd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveDialog::SessionModel(m)) = self.dialogs.active.as_mut() else {
            return;
        };
        if m.busy {
            return;
        }
        let cid = m.conversation_id.clone();
        let aid = m.agent_id.clone();
        let model = if m.model.is_empty() { None } else { Some(m.model.clone()) };
        let effort = if m.effort.is_empty() { None } else { Some(m.effort.clone()) };
        let connected = self
            .runtimes
            .get(&aid)
            .is_some_and(|r| r.connection == "connected");
        m.busy = true;
        m.error.clear();
        cx.notify();

        let task = invoke::<ConversationDetail>(
            cx,
            "set_session_settings",
            json!({
                "id": cid,
                "agentId": aid,
                "model": model,
                "reasoningEffort": effort,
            }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(_) => {
                    let name = this.member_name(&aid);
                    this.close_dialog(cx);
                    if this.selected.as_deref() == Some(&cid) && this.screen == Screen::Chat {
                        this.select_conversation(cid, window, cx);
                    }
                    this.toast(
                        format!(
                            "{name} 的会话设置已保存{}",
                            if connected { "，下一条消息生效" } else { "，连接后应用" }
                        ),
                        false,
                        cx,
                    );
                }
                Err(e) => {
                    let msg = ui::relabel(&e, &this.leader);
                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = msg;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---------- 顶层弹窗渲染 ----------

    /// Hub 顶层弹窗与抽屉统一入口（供 main.rs render 调用）。
    pub fn render_all_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(el) = self.render_member_panel(window, cx) {
            out.push(el);
        }
        if let Some(el) = self.render_services_modals(cx) {
            out.push(div().absolute().inset_0().occlude().child(el).into_any_element());
        }
        if let Some(el) = self.render_native_sessions_modal(cx) {
            out.push(el);
        }
        if let Some(el) = self.render_dialogs_modal(cx) {
            out.push(el);
        }
        if let Some(el) = self.render_conversation_context_menu(window, cx) {
            out.push(el);
        }
        out
    }

    fn render_conversation_context_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.dialogs.context_menu.as_ref()?;
        let vp = window.viewport_size();
        let x = f32::from(menu.position.x).min((f32::from(vp.width) - 180.0).max(12.0));
        let y = f32::from(menu.position.y).min((f32::from(vp.height) - 140.0).max(12.0));
        let conv = menu.conversation.clone();
        let cid_rename = conv.id.clone();
        let conv_archive = conv.clone();
        let cid_delete = conv.id.clone();

        Some(
            div()
                .id("conv-context-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_click(cx.listener(|this, _, _, cx| this.close_context_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_context_menu(cx)))
                .child(
                    div()
                        .id("conv-context-menu")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(164.))
                        .p(px(5.))
                        .rounded(px(12.))
                        .bg(rgba(0xfbfbfffa))
                        .border_1()
                        .border_color(rgba(LINE))
                        .shadow(vec![BoxShadow {
                            color: rgba(0x464a8229).into(),
                            offset: point(px(0.), px(10.)),
                            blur_radius: crate::ui::css_blur(28.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("ctx-conv-rename")
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(8.))
                                .text_size(px(12.5))
                                .text_color(rgba(INK))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0xa598d81f)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_context_menu(cx);
                                    this.start_inline_rename(cid_rename.clone(), window, cx);
                                }))
                                .child("重命名"),
                        )
                        .child(
                            div()
                                .id("ctx-conv-archive")
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(8.))
                                .text_size(px(12.5))
                                .text_color(rgba(INK))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0xa598d81f)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_archive_conversation(conv_archive.clone(), window, cx);
                                }))
                                .child(if conv.archived { "恢复会话" } else { "归档" }),
                        )
                        .child(
                            div()
                                .id("ctx-conv-delete")
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(8.))
                                .text_size(px(12.5))
                                .text_color(rgb(0xb0634f))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgba(0xb0634f1a)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_delete_confirm(cid_delete.clone(), cx);
                                }))
                                .child("删除"),
                        ),
                )
                .into_any_element(),
        )
    }

    /// 消息右键菜单（src/styles.css:29-36 / src/theme.css:263，R4-A-5）：
    /// min-width 204px（190 + padding*2 + border*2）、圆角 12px、高不透亮奶白底 + 双层投影。
    pub fn render_message_context_menu(
        hub: &Hub,
        window: &Window,
        cx: &mut Context<Hub>,
    ) -> Option<AnyElement> {
        let m = hub.chat_overlay.msg_menu()?;
        let at = m.at;
        let selected = m.selected.clone();
        let target = m.target.clone();
        let vp = window.viewport_size();
        let est_h = match (&selected, &target) {
            (Some(_), Some(_)) => 154.,
            (None, Some(_)) => 116.,
            _ => 52.,
        };
        let x = f32::from(at.x).min((f32::from(vp.width) - 216.).max(8.));
        let y = f32::from(at.y).min((f32::from(vp.height) - est_h).max(8.));
        let item = |id: &'static str, label: &'static str, color: u32, hover: u32| {
            div()
                .id(id)
                .w_full()
                .px(px(10.))
                .py(px(9.))
                .rounded(px(5.))
                .text_size(px(13.))
                .text_color(rgb(color))
                .cursor_pointer()
                .hover(move |d| d.bg(rgb(hover)))
                .child(label)
        };
        let mut menu = div()
            .id("msg-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .min_w(px(204.))
            .max_w(px(260.))
            .p(px(6.))
            .rounded(px(12.))
            .bg(rgba(0xfafafffa))
            .border_1()
            .border_color(rgba(0xffffffeb))
            .shadow(vec![
                BoxShadow {
                    color: rgba(0x2834482e).into(),
                    offset: point(px(0.), px(8.)),
                    blur_radius: crate::ui::css_blur(28.),
                    spread_radius: px(0.),
                    inset: false,
                },
                BoxShadow {
                    color: rgba(0x28344812).into(),
                    offset: point(px(0.), px(2.)),
                    blur_radius: crate::ui::css_blur(8.),
                    spread_radius: px(0.),
                    inset: false,
                },
            ])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

        if let Some(sel) = selected {
            let label = if target.is_some() { "复制选中内容" } else { "复制" };
            menu = menu.child(item("msg-copy-sel", label, 0x536277, 0xeef1f6).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(sel.clone()));
                    this.close_message_menu(cx);
                }),
            ));
        }

        if let Some(target) = target {
            let copy_text = target.text.clone();
            let copy_label = if m.selected.is_some() { "复制整条消息" } else { "复制" };
            let del = target;
            menu = menu
                .child(item("msg-copy", copy_label, 0x536277, 0xeef1f6).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        this.close_message_menu(cx);
                    },
                )))
                .child(
                    item("msg-delete", "删除消息", 0xab6659, 0xfaf1ef).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.close_message_menu(cx);
                            this.delete_message(del.clone(), window, cx);
                        },
                    )),
                )
                .child(
                    div()
                        .px(px(10.))
                        .pt(px(2.))
                        .pb(px(6.))
                        .text_size(px(10.))
                        .text_color(rgb(0x96a0ae))
                        .child("删除本机的这条消息"),
                );
        }

        Some(
            div()
                .id("msg-menu-bg")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_message_menu(cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| this.close_message_menu(cx)),
                )
                .child(menu)
                .into_any_element(),
        )
    }

    /// 聊天提问作答弹窗（src/chat_questions.ts:19-33，R4-A-4）：
    /// 只要存在预置选项，统一使用「选项」下拉（默认「自行输入回答」，选中选项后同步写入下方回答框）。
    pub fn render_answer_modal(
        hub: &Hub,
        _window: &Window,
        cx: &mut Context<Hub>,
    ) -> Option<AnyElement> {
        let st = hub.chat_overlay.answer.as_ref()?;
        let q: ChatQuestion = st.q.clone();
        let input = st.input.clone();
        let selected_idx = st.selected_option;
        let opt_open = st.option_open;
        let guard = st.guard.clone();
        let busy = st.busy;
        let error = st.error.clone();
        let btn = hub.btn;

        let selected_label = selected_idx
            .and_then(|i| q.options.get(i))
            .cloned()
            .unwrap_or_else(|| "自行输入回答".to_string());

        let option_field = (!q.options.is_empty()).then(|| {
            let input_custom = input.clone();
            let mut menu_list = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    ui::dropdown_option(
                        "answer-opt-custom",
                        "自行输入回答",
                        selected_idx.is_none(),
                        btn,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(a) = this.chat_overlay.answer.as_mut() {
                            a.selected_option = None;
                            a.option_open = false;
                            a.error.clear();
                        }
                        input_custom.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                        cx.notify();
                    })),
                );
            for (i, opt) in q.options.iter().enumerate() {
                let opt_text = opt.clone();
                let opt_label = opt.clone();
                let input_opt = input.clone();
                menu_list = menu_list.child(
                    ui::dropdown_option(
                        ("answer-opt", i),
                        opt_label,
                        selected_idx == Some(i),
                        btn,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(a) = this.chat_overlay.answer.as_mut() {
                            a.selected_option = Some(i);
                            a.option_open = false;
                            a.error.clear();
                        }
                        input_opt.update(cx, |s, cx| s.set_value(opt_text.clone(), window, cx));
                        cx.notify();
                    })),
                );
            }

            div()
                .relative()
                .mb(px(21.))
                .flex()
                .flex_col()
                .gap(px(9.))
                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("选项"))
                .child(
                    div()
                        .id("answer-opt-trigger")
                        .h(px(40.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(rgba(0xffffff73))
                        .border_1()
                        .border_color(if opt_open { btn.into() } else { rgba(LINE) })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .text_size(px(13.))
                        .text_color(rgba(INK))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(a) = this.chat_overlay.answer.as_mut() {
                                a.option_open = !a.option_open;
                            }
                            cx.notify();
                        }))
                        .child(div().flex_1().min_w_0().truncate().child(selected_label))
                        .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                )
                .when(opt_open, |d| {
                    d.child(ui::dropdown_overlay(
                        "answer-opt-menu",
                        66.,
                        426.,
                        220.,
                        menu_list.into_any_element(),
                    ))
                })
        });

        let (group, drop_input) = (q.conversation_id.clone(), input.clone());
        let body = div()
            .id("answer-modal-body")
            .flex()
            .flex_col()
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(a) = this.chat_overlay.answer.as_mut() {
                    if a.option_open {
                        a.option_open = false;
                        cx.notify();
                    }
                }
            }))
            .when_some(option_field, |d, f| d.child(f))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("回答"))
                    .child(
                        div()
                            .id("answer-box")
                            .min_h(px(86.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(rgba(LINE))
                            .on_drop(cx.listener(
                                move |this, paths: &ExternalPaths, window, cx| {
                                    this.stage_external_paths_for_answer(
                                        group.clone(),
                                        drop_input.clone(),
                                        paths.paths().to_vec(),
                                        window,
                                        cx,
                                    )
                                },
                            ))
                            .child(Textarea::new(&input).appearance(false).h(px(64.))),
                    ),
            )
            .when(!error.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(10.))
                        .text_size(px(12.))
                        .text_color(rgb(0xb0634f))
                        .child(error),
                )
            })
            .child(
                div()
                    .mt(px(25.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(rgb(0x7f86a3))
                            .child("提交后继续此私聊"),
                    )
                    .child(text_button("answer-ignore", "忽略").when(busy, |d| d.opacity(0.55)).when(!busy, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.submit_answer(true, cx)))
                    }))
                    .child(
                        primary_button(
                            "answer-submit",
                            btn,
                            if busy { "提交中…" } else { "提交回答并继续" },
                            busy,
                        )
                        .h(px(34.))
                        .rounded(px(9.))
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.submit_answer(false, cx)))
                        }),
                    ),
            );

        let name = hub.member_name(&q.agent_id);
        let modal = ui::modal_shell(
            "answer-modal",
            480.,
            format!("{name} 等待你的回答"),
            q.prompt,
            1.,
            guard,
            body.into_any_element(),
            cx.listener(|this, _, _, cx| this.close_answer(cx)),
        );
        Some(
            div()
                .id("answer-focus")
                .absolute()
                .inset_0()
                .child(modal)
                .into_any_element(),
        )
    }

    pub fn render_dialogs_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.dialogs.active.as_ref()? {
            ActiveDialog::NewConversation(_) => self.render_new_conversation_modal(cx),
            ActiveDialog::ProjectBinding(_) => self.render_project_binding_modal(cx),
            ActiveDialog::ConversationActions(_) => self.render_conversation_actions_modal(cx),
            ActiveDialog::DeleteConfirm(_) => self.render_delete_confirm_modal(cx),
            ActiveDialog::GroupDiscussion(_) => self.render_group_discussion_modal(cx),
            ActiveDialog::SessionModel(_) => self.render_session_model_modal(cx),
        }
    }

    fn render_modal_shell(
        &mut self,
        id: &'static str,
        max_w: f32,
        title: String,
        subtitle: String,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.motion.open_overlay("dialog-modal", OverlayKind::Modal);
        let frame = self.motion.overlay_frame("dialog-modal");
        let guard = self.dialogs.modal_guard.clone();
        let inner_body = div()
            .id(SharedString::from(format!("{id}-body")))
            .on_click(cx.listener(|this, _, _, cx| {
                let mut changed = false;
                match this.dialogs.active.as_mut() {
                    Some(ActiveDialog::ProjectBinding(m)) => {
                        if m.project_dropdown_open || m.coordinator_dropdown_open || m.open_picker_dd.is_some() {
                            m.project_dropdown_open = false;
                            m.coordinator_dropdown_open = false;
                            m.open_picker_dd = None;
                            changed = true;
                        }
                    }
                    Some(ActiveDialog::GroupDiscussion(m)) => {
                        if m.rounds_open {
                            m.rounds_open = false;
                            changed = true;
                        }
                    }
                    Some(ActiveDialog::SessionModel(m)) => {
                        if m.open_dropdown.take().is_some() {
                            changed = true;
                        }
                    }
                    _ => {}
                }
                if changed {
                    cx.notify();
                }
            }))
            .child(body);
        let animated_body = self.motion.apply_modal_in("dialog-modal", inner_body);

        ui::modal_shell(
            id,
            max_w,
            title,
            subtitle,
            frame.backdrop_alpha,
            guard,
            animated_body.into_any_element(),
            cx.listener(|this, _, _, cx| this.close_dialog(cx)),
        )
        .into_any_element()
    }

    fn render_new_conversation_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::NewConversation(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let kind = m.kind;
        let busy = m.busy;
        let err = m.error.clone();
        let title_input = m.title_input.clone();
        let selected_members = m.selected_members.clone();

        let kind_tabs = div()
            .p(px(4.))
            .mb(px(10.))
            .rounded(px(9.))
            .bg(rgba(0xffffff80))
            .flex()
            .gap(px(4.))
            .children([
                (NewConvKind::Direct, "chat", "私聊"),
                (NewConvKind::Group, "group", "群聊"),
            ].into_iter().enumerate().map(|(i, (k, ic, lbl))| {
                let on = kind == k;
                div()
                    .id(("new-conv-kind", i))
                    .flex_1()
                    .h(px(32.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(on, |d| {
                        d.bg(rgba(0xffffffeb))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba(INK))
                            .shadow(vec![BoxShadow {
                                color: rgba(0x464a8214).into(),
                                offset: point(px(0.), px(2.)),
                                blur_radius: crate::ui::css_blur(6.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                    })
                    .when(!on, |d| d.text_color(rgb(0x666d8c)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                            if m.kind != k {
                                m.kind = k;
                                m.selected_members = Self::default_members_for_kind(k);
                                m.error.clear();
                            }
                            cx.notify();
                        }
                    }))
                    .child(icon(ic, 14., if on { rgba(INK) } else { rgb(0x666d8c).into() }))
                    .child(lbl)
            }));

        let member_pool = self.agents.clone();
        let faces: Vec<_> = member_pool
            .iter()
            .map(|agent| self.agent_face(&agent.id))
            .collect();
        let member_rows: Vec<AnyElement> = member_pool
            .into_iter()
            .zip(faces)
            .enumerate()
            .map(|(i, (agent, face))| {
                let checked = selected_members.contains(&agent.id);
                let aid = agent.id.clone();
                div()
                    .id(("new-conv-member", i))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(if checked { btn.opacity(0.55) } else { rgba(LINE).into() })
                    .bg(if checked { btn.opacity(0.16) } else { rgba(0xffffffb8).into() })
                    .hover(|d| d.bg(rgba(0xffffffeb)))
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                            if m.kind == NewConvKind::Direct {
                                m.selected_members.clear();
                                m.selected_members.insert(aid.clone());
                            } else if m.selected_members.contains(&aid) {
                                m.selected_members.remove(&aid);
                            } else {
                                m.selected_members.insert(aid.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .child(if kind == NewConvKind::Direct {
                        div()
                            .size(px(14.))
                            .rounded_full()
                            .border_1()
                            .border_color(if checked { btn } else { rgb(0xb0b7c8).into() })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(checked, |d| d.child(div().size(px(8.)).rounded_full().bg(btn)))
                            .into_any_element()
                    } else {
                        ui::checkbox(("new-conv-cb", i), checked, btn, false).into_any_element()
                    })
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

        let member_hint = match kind {
            NewConvKind::Direct => "选择一位成员",
            NewConvKind::Group => "选择一至五位成员（同一成员在项目里多开的会话也算成员）",
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(kind_tabs)
            .child(
                div()
                    .mb(px(9.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("会话名称"))
                    .child(
                        div()
                            .h(px(40.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(Input::new(&title_input).appearance(false).text_size(px(13.)))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(member_hint))
                    .child(
                        div()
                            .id("new-conv-members")
                            .max_h(px(370.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(9.))
                            .children(member_rows),
                    ),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(13.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child("现有会话与私人记忆保持独立"))
                    .child(
                        modal_primary_icon_button(
                            "new-conv-submit",
                            btn,
                            "arrow",
                            if busy { "创建中…" } else { "创建会话" },
                            busy,
                        )
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| this.submit_new_conversation(window, cx)))
                        }),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "new-conv-modal",
            480.,
            "新建会话".into(),
            "选择对话成员，为这个话题留一个独立空间。".into(),
            body,
            cx,
        ))
    }

    fn render_project_binding_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::ProjectBinding(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let busy = m.busy;
        let picking = m.picking_folder;
        let can_pick_folder = supports_desktop_only(cx);
        let err = m.error.clone();
        let projects = m.projects.clone();
        let selected_pid = m.selected_project_id.clone();
        let current_proj = m.current_project.clone();
        let dd_open = m.project_dropdown_open;
        let coord_open = m.coordinator_dropdown_open;
        let coordinator = m.coordinator.clone();
        let members = m.members.clone();
        let picker_rows = m.picker_rows.clone();
        let open_picker_dd = m.open_picker_dd.clone();
        let summary_enabled = m.summary_enabled;
        let release_armed = m.release_armed;
        let folder_hint = m.folder_hint.clone();
        let proj_name_input = m.project_name_input.clone();
        let proj_root_input = m.project_root_input.clone();

        let selected_label = selected_pid
            .as_ref()
            .and_then(|pid| projects.iter().find(|p| &p.id == pid))
            .map(|p| p.name.clone())
            .or_else(|| current_proj.as_ref().filter(|cp| selected_pid.as_deref() == Some(cp.id.as_str())).map(|cp| cp.name.clone()))
            .unwrap_or_else(|| "登记新项目".into());
        let selected_info = selected_pid
            .as_ref()
            .and_then(|pid| projects.iter().find(|p| &p.id == pid))
            .or_else(|| current_proj.as_ref().filter(|cp| selected_pid.as_deref() == Some(cp.id.as_str())))
            .map(|p| plain_path(&p.root).to_string())
            .unwrap_or_default();
        let choosing = current_proj
            .as_ref()
            .is_none_or(|cp| selected_pid.as_deref() != Some(cp.id.as_str()));
        let can_release = selected_pid.is_some() && choosing;

        let proj_menu_content = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(
                ui::dropdown_option("bind-proj-opt-new", "登记新项目", selected_pid.is_none(), btn)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                            m.selected_project_id = None;
                            m.summary_enabled = false;
                            m.release_armed = false;
                            m.project_dropdown_open = false;
                        }
                        cx.notify();
                    })),
            )
            .children(projects.into_iter().enumerate().map(|(idx, pr)| {
                let pid = pr.id.clone();
                let se = pr.summary_enabled;
                let selected = selected_pid.as_deref() == Some(pid.as_str());
                ui::dropdown_option(("bind-proj-opt", idx), pr.name, selected, btn)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                            m.selected_project_id = Some(pid.clone());
                            m.summary_enabled = se;
                            m.release_armed = false;
                            m.project_dropdown_open = false;
                        }
                        cx.notify();
                    }))
            }))
            .into_any_element();

        let coord_menu_content = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(members.iter().cloned().enumerate().map(|(idx, id)| {
                let name = self.global_name(&id);
                let selected = id == coordinator;
                ui::dropdown_option(("bind-coord-opt", idx), name, selected, btn)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                            m.coordinator = id.clone();
                            m.coordinator_dropdown_open = false;
                            m.picker_rows = rebuild_binding_picker_rows(
                                &m.picker_rows,
                                &m.members,
                                &m.coordinator,
                                &mut m.row_seq,
                            );
                        }
                        cx.notify();
                    }))
            }))
            .into_any_element();

        // 构造「各成员的会话」列表行（G-019）
        let leader = self.leader.clone();
        let mut seat_ordinals: HashMap<String, usize> = HashMap::new();
        let extra_counts: HashMap<String, usize> = {
            let mut counts = HashMap::new();
            for r in &picker_rows {
                if r.is_seat {
                    *counts.entry(r.agent_id.clone()).or_insert(0) += 1;
                }
            }
            counts
        };

        let picker_row_els: Vec<AnyElement> = picker_rows
            .iter()
            .map(|row| {
                let rkey = row.row_key.clone();
                let aid = row.agent_id.clone();
                let base = base_agent(&aid).to_string();
                let brain_row = is_brain(&aid);
                let name = self.global_name(&base);
                let row_title = if brain_row {
                    format!("{} · {name}", ld(&leader, false, true))
                } else if row.is_seat {
                    let n = seat_ordinals.entry(aid.clone()).or_insert(0);
                    *n += 1;
                    format!("{name}（额外会话 #{}）", *n)
                } else {
                    name
                };
                let dd_key = format!("bind-sess-{rkey}");
                let dd_is_open = open_picker_dd.as_deref() == Some(dd_key.as_str());
                let sessions = self.native_sessions.lists.get(&base).cloned().unwrap_or_default();
                let loading = self.native_sessions.loading.contains(&base);
                let load_err = self.native_sessions.errors.get(&base).cloned();

                let selected_id = row.native_session_id.clone().unwrap_or_default();
                let row_picked = row.picked;
                let selected_label = if !row_picked {
                    KEEP_SESSION_LABEL.to_string()
                } else if selected_id.is_empty() {
                    "新建会话".to_string()
                } else if let Some(s) = sessions.iter().find(|s| s.id == selected_id) {
                    format!(
                        "{} · {} · {}",
                        normalize_session_title(s.title.as_deref()),
                        format_session_when(s.updated_at.as_deref()),
                        short_session_id(&s.id)
                    )
                } else {
                    format!("当前绑定 · {}（列表里未找到）", short_session_id(&selected_id))
                };

                // (选过吗, 会话 id, 目录, 文字)：第一项「沿用」＝不动这一行。
                let mut menu_opts: Vec<(bool, Option<String>, Option<String>, String)> = vec![
                    (false, None, None, KEEP_SESSION_LABEL.to_string()),
                    (true, None, None, "新建会话".to_string()),
                ];
                for s in &sessions {
                    let lbl = format!(
                        "{} · {} · {}",
                        normalize_session_title(s.title.as_deref()),
                        format_session_when(s.updated_at.as_deref()),
                        short_session_id(&s.id)
                    );
                    menu_opts.push((true, Some(s.id.clone()), s.cwd.clone(), lbl));
                }
                if !selected_id.is_empty() && !sessions.iter().any(|s| s.id == selected_id) {
                    menu_opts.push((
                        true,
                        Some(selected_id.clone()),
                        row.native_cwd.clone(),
                        format!("当前绑定 · {}（列表里未找到）", short_session_id(&selected_id)),
                    ));
                }

                let note_el: AnyElement = if let Some(e) = load_err {
                    let base_c = base.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().min_w_0().text_size(px(11.)).text_color(rgb(0x8a90a8)).truncate().child(ui::relabel(&e, &leader)))
                        .child(
                            text_button(SharedString::from(format!("bind-modal-conn-{rkey}")), "连接后读取")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.connect_member_from_binding_modal(base_c.clone(), cx);
                                })),
                        )
                        .into_any_element()
                } else if loading {
                    div().text_size(px(11.)).text_color(rgb(0x8a90a8)).child("正在读取已有会话…").into_any_element()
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

                let can_add_seat = !brain_row && !row.is_seat && extra_counts.get(&aid).copied().unwrap_or(0) < 3;
                let rkey_plus = rkey.clone();
                let rkey_drop = rkey.clone();
                let rkey_toggle = dd_key.clone();
                let rkey_pick = rkey.clone();

                let mut head = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child(row_title));
                if !brain_row && !row.is_seat {
                    head = head.child(
                        div()
                            .id(SharedString::from(format!("seat-plus-{rkey}")))
                            .size(px(22.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgba(LINE))
                            .bg(rgba(0xffffff8c))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .text_color(rgb(0x4a5275))
                            .when(!can_add_seat || busy, |d| d.opacity(0.4))
                            .tooltip(ui::hover_tip("给这位成员多开一个平行会话（最多 4 个）"))
                            .when(can_add_seat && !busy, |d| {
                                d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffe6))).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                            insert_extra_seat_row(&mut m.picker_rows, &rkey_plus, &mut m.row_seq);
                                        }
                                        cx.notify();
                                    },
                                ))
                            })
                            .child("＋"),
                    );
                } else if row.is_seat {
                    head = head.child(
                        div()
                            .id(SharedString::from(format!("seat-drop-{rkey}")))
                            .size(px(22.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgba(LINE))
                            .bg(rgba(0xffffff8c))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .text_color(rgb(0x8a90a8))
                            .tooltip(ui::hover_tip("移除这个额外会话"))
                            .when(!busy, |d| {
                                d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffe6))).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                            m.picker_rows.retain(|r| r.row_key != rkey_drop);
                                            if m.open_picker_dd.as_deref() == Some(format!("bind-sess-{rkey_drop}").as_str()) {
                                                m.open_picker_dd = None;
                                            }
                                        }
                                        cx.notify();
                                    },
                                ))
                            })
                            .child("×"),
                    );
                }

                let menu_content = div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .children(menu_opts.into_iter().enumerate().map(|(idx, (picked, sid, scwd, lbl))| {
                        let is_sel = picked == row_picked && (!picked || sid.as_deref().unwrap_or("") == selected_id);
                        let rkey_p = rkey_pick.clone();
                        ui::dropdown_option(
                            SharedString::from(format!("bind-sess-opt-{rkey_p}-{idx}")),
                            lbl,
                            is_sel,
                            btn,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                if let Some(item) = m.picker_rows.iter_mut().find(|r| r.row_key == rkey_p) {
                                    item.native_session_id = sid.clone();
                                    item.native_cwd = scwd.clone();
                                    item.picked = picked;
                                }
                                m.open_picker_dd = None;
                            }
                            cx.notify();
                        }))
                    }))
                    .into_any_element();

                div()
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(rgba(0xffffff59))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(head)
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id(SharedString::from(format!("bind-sess-trigger-{rkey}")))
                                    .h(px(32.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .bg(rgba(0xffffff73))
                                    .border_1()
                                    .border_color(if dd_is_open { btn.into() } else { rgba(LINE) })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(12.))
                                    .text_color(rgba(INK))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                            m.project_dropdown_open = false;
                                            m.coordinator_dropdown_open = false;
                                            m.open_picker_dd = if m.open_picker_dd.as_deref() == Some(rkey_toggle.as_str()) {
                                                None
                                            } else {
                                                Some(rkey_toggle.clone())
                                            };
                                        }
                                        cx.notify();
                                    }))
                                    .child(div().flex_1().min_w_0().truncate().child(selected_label))
                                    .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                            )
                            .when(dd_is_open, |d| {
                                d.child(ui::dropdown_overlay(
                                    SharedString::from(format!("bind-sess-menu-{rkey}")),
                                    36.,
                                    320.,
                                    210.,
                                    menu_content,
                                ))
                            }),
                    )
                    .child(note_el)
                    .into_any_element()
            })
            .collect();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("已登记项目"))
                    .child(
                        div()
                            .id("bind-proj-choice")
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(if dd_open { btn.into() } else { rgba(LINE) })
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(rgba(INK))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                    m.project_dropdown_open = !m.project_dropdown_open;
                                    m.coordinator_dropdown_open = false;
                                    m.open_picker_dd = None;
                                    cx.notify();
                                }
                            }))
                            .child(selected_label)
                            .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                    )
                    .when(dd_open, |d| {
                        d.child(ui::dropdown_overlay("bind-proj-menu", 58., 320., 220., proj_menu_content))
                    }),
            )
            .when(selected_pid.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("项目名称"))
                        .child(
                            div()
                                .h(px(34.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff73))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(Input::new(&proj_name_input).appearance(false).text_size(px(12.5)))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("项目目录"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(34.))
                                        .px(px(10.))
                                        .rounded(px(8.))
                                        .bg(rgba(0xffffff73))
                                        .border_1()
                                        .border_color(rgba(LINE))
                                        .flex()
                                        .items_center()
                                        .child(div().flex_1().min_w_0().child(Input::new(&proj_root_input).appearance(false).text_size(px(12.5)))),
                                )
                                .when(can_pick_folder, |d| {
                                    d.child(
                                        modal_secondary_button(
                                            "bind-pick-folder",
                                            if picking { "选择中…" } else { "选择…" },
                                            busy || picking,
                                        )
                                        .tooltip(ui::hover_tip("选择项目目录"))
                                        .when(!busy && !picking, |d| {
                                            d.on_click(cx.listener(|this, _, window, cx| {
                                                this.pick_folder_for_binding_dialog(window, cx);
                                            }))
                                        }),
                                    )
                                }),
                        )
                        .when(!folder_hint.is_empty(), |d| {
                            d.child(div().text_size(px(11.5)).text_color(rgb(0x9a6d28)).child(folder_hint))
                        }),
                )
            })
            .when(!selected_info.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .max_w_full()
                                .px(px(11.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff8c))
                                .border_1()
                                .border_color(rgba(0xffffffd9))
                                .text_size(px(12.))
                                .text_color(rgb(0x666d8c))
                                .truncate()
                                .child(selected_info),
                        )
                        .when(can_release, |d| {
                            d.child(
                                text_button(
                                    "bind-release-proj",
                                    if release_armed { "再点一次确认解除" } else { "解除登记" },
                                )
                                .tooltip(ui::hover_tip("把这个项目从目录上解开、从列表里拿掉；归档群的聊天和协作历史保留"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.release_selected_project_cmd(window, cx);
                                })),
                            )
                        }),
                )
            })
            .when(choosing && !members.is_empty(), |d| {
                let cname = if coordinator.is_empty() {
                    "选择主脑".into()
                } else {
                    self.global_name(&coordinator)
                };
                d.child(
                    div()
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgba(0xffffff59))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("各成员的会话"))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(format!("{}由谁当", ld(&leader, false, true))))
                                .child(
                                    div()
                                        .id("bind-coord-choice")
                                        .h(px(34.))
                                        .px(px(10.))
                                        .rounded(px(8.))
                                        .bg(rgba(0xffffff73))
                                        .border_1()
                                        .border_color(if coord_open { btn.into() } else { rgba(LINE) })
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_size(px(12.5))
                                        .text_color(rgba(INK))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                                m.coordinator_dropdown_open = !m.coordinator_dropdown_open;
                                                m.project_dropdown_open = false;
                                                m.open_picker_dd = None;
                                                cx.notify();
                                            }
                                        }))
                                        .child(cname)
                                        .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                                )
                                .when(coord_open, |d| {
                                    d.child(ui::dropdown_overlay("bind-coord-menu", 58., 280., 200., coord_menu_content))
                                }),
                        )
                        .child(
                            div()
                                .id("bind-session-list")
                                .max_h(px(340.))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .children(picker_row_els),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .line_height(px(17.))
                                .text_color(rgb(0x8a90a8))
                                .child(format!(
                                    "可以让成员（含{}）续接它们自己已有的原生会话；保持「沿用现有会话」时，换项目会把{}会话一起带过来，成员在新项目里新开。点「＋」给同一成员再开一个平行的会话（模型可同可不同），{}会把它们当作不同成员派活。项目开始后也能在成员面板里切换。",
                                    ld(&leader, true, false),
                                    ld(&leader, false, true),
                                    ld(&leader, false, true)
                                )),
                        ),
                )
            })
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(rgba(0xffffff73))
                    .border_1()
                    .border_color(rgba(0xffffffd9))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("bind-proj-summary")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                    m.summary_enabled = !m.summary_enabled;
                                    cx.notify();
                                }
                            }))
                            .child(ui::checkbox("bind-proj-summary-cb", summary_enabled, btn, false))
                            .child(div().text_size(px(12.5)).text_color(rgba(INK)).child(format!("将此项目开发摘要共享给{}", self.member_name("albion-wsl")))),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(19.))
                            .text_color(rgb(0x666d8c))
                            .child(format!(
                                "默认关闭。开启后只共享{}在项目群里发的进展摘要，从之后的消息开始生效；已经说过或已经提交的内容不会被撤回。",
                                ld(&leader, true, true)
                            )),
                    ),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(13.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(if current_proj.is_some() {
                        modal_secondary_button("bind-proj-unbind", "解除绑定", busy)
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_project_binding(true, window, cx);
                                }))
                            })
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(0x8a90a8))
                            .child("同群历史只作背景，本次消息定义当前目标")
                            .into_any_element()
                    })
                    .child(
                        primary_button("bind-proj-submit", btn, if busy { "保存中…" } else { "绑定项目" }, busy)
                            .h(px(34.))
                            .rounded(px(9.))
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_project_binding(false, window, cx);
                                }))
                            }),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "project-binding-modal",
            600.,
            "绑定项目".into(),
            "为当前群聊选择唯一项目目录。若目录还没有 Git 仓库，同席会创建本地仓库和安全基线提交，不会推送。绑定后直接在群里交流与开发。".into(),
            body,
            cx,
        ))
    }

    fn render_conversation_actions_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::ConversationActions(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let conv = m.conversation.clone();
        let cid = conv.id.clone();
        let is_group = conv.kind == "group";
        let busy = m.busy;
        let err = m.error.clone();
        let project_busy = should_disable_project_roster(
            self.discussions_latest.as_ref(),
            &self.live_brain_jobs,
            &cid,
        );

        let action_row = |id: &'static str, glyph: &'static str, title: String, note: String, danger: bool, disabled: bool| {
            let color = if danger { rgb(0xb08271).into() } else { rgba(INK) };
            let mut row = div()
                .id(id)
                .px(px(8.))
                .py(px(13.))
                .rounded(px(10.))
                .bg(transparent_black())
                .flex()
                .items_center()
                .gap(px(10.));
            if disabled {
                row = row.opacity(0.45);
            } else {
                row = row.cursor_pointer().hover(|d| d.bg(rgba(0xffffff80)));
            }
            row.child(icon(glyph, 16., color))
                .child(div().text_size(px(12.5)).text_color(color).child(title))
                .child(div().ml_auto().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child(note))
        };

        let cid_bind = cid.clone();
        let cid_mem = cid.clone();
        let conv_arch = conv.clone();
        let cid_del = cid.clone();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mb(px(21.))
                            .flex()
                            .flex_col()
                            .gap(px(9.))
                            .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("会话名称"))
                            .child(
                                div()
                                    .h(px(40.))
                                    .px(px(12.))
                                    .rounded(px(8.))
                                    .bg(rgba(0xffffff73))
                                    .border_1()
                                    .border_color(rgba(LINE))
                                    .flex()
                                    .items_center()
                                    .child(div().flex_1().min_w_0().child(Input::new(&m.title_input).appearance(false).text_size(px(13.)))),
                            ),
                    )
                    .child(
                        modal_primary_icon_button(
                            "actions-save-name",
                            btn,
                            "edit",
                            if busy { "保存中…" } else { "保存名称" },
                            busy,
                        )
                        .h(px(38.))
                        .w_full()
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.submit_rename_from_actions(window, cx);
                            }))
                        }),
                    ),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().mt(px(8.)).text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(div().h(px(1.)).mt(px(21.)).mb(px(9.)).bg(rgba(LINE)))
            .when(is_group, |d| {
                let mut proj_row = action_row(
                    "act-bind-proj",
                    "folder",
                    if m.has_project { "项目目录与开发摘要".into() } else { "选择项目目录".into() },
                    if project_busy {
                        "跑任务或讨论中，完事后再换".into()
                    } else if m.has_project {
                        format!(
                            "{} · 摘要{}",
                            m.project_name,
                            if m.summary_enabled { "已共享" } else { "未共享" }
                        )
                    } else {
                        "还没绑定".into()
                    },
                    false,
                    project_busy,
                );
                if !project_busy {
                    proj_row = proj_row.on_click(cx.listener(move |this, _, window, cx| {
                        this.close_dialog(cx);
                        this.open_project_binding(cid_bind.clone(), window, cx);
                    }));
                }
                d.child(proj_row).child(
                    action_row(
                        "act-members",
                        "group",
                        "管理群聊成员".into(),
                        format!("{} 位成员", conv.members.len()),
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_dialog(cx);
                        this.open_member_panel(cid_mem.clone(), window, cx);
                    })),
                )
            })
            .child(
                action_row(
                    "act-archive",
                    "archive",
                    if conv.archived { "恢复会话".into() } else { "归档会话".into() },
                    if conv.archived { "回到最近会话".into() } else { "保留全部历史".into() },
                    false,
                    false,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_dialog(cx);
                    this.toggle_archive_conversation(conv_arch.clone(), window, cx);
                })),
            )
            .child(
                action_row(
                    "act-delete",
                    "close",
                    "删除会话".into(),
                    "删除前会再次确认".into(),
                    true,
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_delete_confirm(cid_del.clone(), cx);
                })),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "conv-actions-modal",
            480.,
            "会话设置".into(),
            "改名与归档会保留历史和会话映射。".into(),
            body,
            cx,
        ))
    }

    fn render_delete_confirm_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::DeleteConfirm(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let busy = m.busy;
        let err = m.error.clone();
        let conv = m.conversation.clone();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(21.))
                    .text_color(rgb(0xad8b77))
                    .child("此操作不可撤销。其他会话保持独立。"),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(11.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        modal_secondary_button("del-cancel", "保留会话", busy)
                            .when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))),
                    )
                    .child(
                        div()
                            .id("del-confirm")
                            .h(px(34.))
                            .px(px(16.))
                            .rounded(px(9.))
                            .bg(rgb(0xa36a58))
                            .flex()
                            .items_center()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(white())
                            .when(busy, |d| d.opacity(0.55))
                            .when(!busy, |d| {
                                d.cursor_pointer()
                                    .hover(|d| d.bg(rgb(0x935d4c)))
                                    .on_click(cx.listener(|this, _, window, cx| this.confirm_delete_cmd(window, cx)))
                            })
                            .child(if busy { "删除中…" } else { "确认删除" }),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "delete-confirm-modal",
            480.,
            "删除这个会话？".into(),
            format!(
                "“{}”中的 {} 条本地消息和会话映射将被删除。",
                conv.title, conv.message_count
            ),
            body,
            cx,
        ))
    }

    fn render_group_discussion_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::GroupDiscussion(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let cid = m.conversation_id.clone();
        let members = m.members.clone();
        let participants = m.participants.clone();
        let rounds = m.rounds;
        let rounds_open = m.rounds_open;
        let disc = m.discussion.clone();
        let busy_disc = discussion_busy(disc.as_ref());
        let connecting = m.connecting;
        let cancel_busy = m.busy;
        let err = m.error.clone();

        let status_text = if let Some(d) = &disc {
            let label = match d.status.as_str() {
                "running" => "讨论进行中",
                "cancelling" => "等待当前成员停止，后续发言已取消",
                "completed" => "讨论已完成",
                "interrupted" => "讨论已停止",
                "failed" => "讨论失败",
                _ => d.status.as_str(),
            };
            let done = d.turns.iter().filter(|t| t.status == "completed").count();
            let total = d.participants.len() * (d.rounds as usize);
            let active_turn = d
                .turns
                .iter()
                .find(|t| matches!(t.status.as_str(), "starting" | "running" | "cancelling"))
                .map(|t| format!(" · 第 {} 轮 {}", t.round.unwrap_or(1), self.member_name(&t.agent_id)))
                .unwrap_or_default();
            let err_part = d
                .error
                .as_deref()
                .map(|e| format!(" · {e}"))
                .unwrap_or_default();
            format!("{label} · {done}/{total} 次发言{active_turn}{err_part}")
        } else {
            format!(
                "选择二至五位成员，按顺序共享群内发言。{}暂时只参加私聊。",
                self.member_name("albion-wsl")
            )
        };

        let all_ready = participants.len() >= 2
            && members
                .iter()
                .filter(|id| participants.contains(*id))
                .all(|id| {
                    self.runtimes
                        .get(id)
                        .is_some_and(|r| r.connection == "connected")
                });

        let faces: Vec<_> = members.iter().map(|id| self.agent_face(id)).collect();
        let rows: Vec<AnyElement> = members
            .into_iter()
            .zip(faces)
            .enumerate()
            .map(|(i, (id, face))| {
                let checked = participants.contains(&id);
                let connected = self
                    .runtimes
                    .get(&id)
                    .is_some_and(|r| r.connection == "connected");
                let name = self.member_name(&id);
                let cid_save = cid.clone();
                div()
                    .id(("disc-member", i))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(if checked { btn.opacity(0.14) } else { rgba(0xffffff73).into() })
                    .border_1()
                    .border_color(if checked { btn.opacity(0.35) } else { rgba(LINE).into() })
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(!busy_disc, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                                if m.participants.contains(&id) {
                                    m.participants.remove(&id);
                                } else {
                                    m.participants.insert(id.clone());
                                }
                                let ordered: Vec<String> = m
                                    .members
                                    .iter()
                                    .filter(|x| m.participants.contains(*x))
                                    .cloned()
                                    .collect();
                                save_discussion_prefs(
                                    &cid_save,
                                    &DiscussionPrefs {
                                        participants: ordered,
                                        rounds: m.rounds,
                                    },
                                );
                                this.sync_chat_discussion_from_prefs(&cid_save);
                                cx.notify();
                            }
                        }))
                    })
                    .child(ui::checkbox(("disc-member-cb", i), checked, btn, busy_disc))
                    .child(ui::face(&face, 24., 7., 1.))
                    .child(div().text_size(px(12.5)).text_color(rgba(INK)).child(name))
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(11.))
                            .text_color(if connected { rgb(0x4a9f7b) } else { rgb(0x8a90a8) })
                            .child(if connected { "已连接" } else { "未连接" }),
                    )
                    .into_any_element()
            })
            .collect();

        let cid_rounds = cid.clone();
        let rounds_menu = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children([1u32, 2, 3].into_iter().map(|r| {
                let cid_r = cid_rounds.clone();
                let is_sel = rounds == r;
                ui::dropdown_option(("disc-round-opt", r as usize), format!("{r} 轮"), is_sel, btn)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                            m.rounds = r;
                            m.rounds_open = false;
                            let ordered: Vec<String> = m
                                .members
                                .iter()
                                .filter(|x| m.participants.contains(*x))
                                .cloned()
                                .collect();
                            save_discussion_prefs(
                                &cid_r,
                                &DiscussionPrefs {
                                    participants: ordered,
                                    rounds: r,
                                },
                            );
                            this.sync_chat_discussion_from_prefs(&cid_r);
                            cx.notify();
                        }
                    }))
            }))
            .into_any_element();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("参与讨论的成员"))
            .child(div().flex().flex_col().gap(px(6.)).children(rows))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("讨论轮次"))
                    .child(
                        div()
                            .id("disc-rounds-trigger")
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(if rounds_open { btn.into() } else { rgba(LINE) })
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(rgba(INK))
                            .when(!busy_disc, |d| {
                                d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                                        m.rounds_open = !m.rounds_open;
                                        cx.notify();
                                    }
                                }))
                            })
                            .child(format!("{rounds} 轮"))
                            .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                    )
                    .when(rounds_open && !busy_disc, |d| {
                        d.child(ui::dropdown_overlay("disc-rounds-menu", 58., 240., 160., rounds_menu))
                    }),
            )
            .child(
                div()
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(rgba(0xffffff59))
                    .text_size(px(12.))
                    .text_color(rgb(0x666d8c))
                    .child(status_text),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(13.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        modal_secondary_button(
                            "disc-connect-btn",
                            if connecting {
                                "正在连接…"
                            } else if all_ready {
                                "参与成员已连接"
                            } else {
                                "连接参与成员"
                            },
                            connecting || busy_disc || participants.len() < 2,
                        )
                        .when(!connecting && !busy_disc && participants.len() >= 2, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.connect_discussion_members_cmd(cx)))
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(busy_disc, |d| {
                                d.child(
                                    modal_secondary_button("disc-cancel-btn", "停止讨论", cancel_busy)
                                        .when(!cancel_busy, |d| {
                                            d.on_click(cx.listener(|this, _, _, cx| this.cancel_discussion_cmd(cx)))
                                        }),
                                )
                            })
                            .child(
                                primary_button("disc-done-btn", btn, "完成", false)
                                    .h(px(34.))
                                    .rounded(px(9.))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                            ),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "group-discussion-modal",
            500.,
            "群聊讨论设置".into(),
            "配置普通群聊的参与成员与讨论轮次。".into(),
            body,
            cx,
        ))
    }

    fn render_session_model_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::SessionModel(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let aid = m.agent_id.clone();
        let rt = self.runtimes.get(&aid);
        let connected = rt.is_some_and(|r| r.connection == "connected");
        let models = rt.map(|r| r.models.clone()).unwrap_or_default();
        let inherited = rt.and_then(|r| r.default_model.clone());
        let providers = model_providers(&models);
        let open_dd = m.open_dropdown.clone();
        let connecting = m.connecting;
        let busy = m.busy;
        let archived = m.archived;
        let err = m.error.clone();

        let efforts_for_model = |models_list: &[crate::types::ModelOption], target_id: &str| -> Vec<String> {
            models_list
                .iter()
                .find(|item| item.id == target_id)
                .map(|item| item.efforts.clone())
                .unwrap_or_else(|| DEFAULT_EFFORTS.iter().map(|s| (*s).to_string()).collect())
        };

        let selected_for_effort = if m.model.is_empty() {
            inherited.as_deref().unwrap_or("")
        } else {
            m.model.as_str()
        };
        let efforts = efforts_for_model(&models, selected_for_effort);

        let default_model_label = match &inherited {
            Some(dm) => {
                let dn = models
                    .iter()
                    .find(|x| &x.id == dm)
                    .map(|x| if x.name.is_empty() { x.id.clone() } else { x.name.clone() })
                    .unwrap_or_else(|| dm.clone());
                format!("沿用本机默认 · {dn}")
            }
            None => "沿用本机默认".into(),
        };

        let model_label = if m.model.is_empty() {
            default_model_label.clone()
        } else {
            models
                .iter()
                .find(|x| x.id == m.model)
                .map(|x| if x.name.is_empty() { x.id.clone() } else { x.name.clone() })
                .unwrap_or_else(|| format!("{} · 当前目录不可用", m.model))
        };

        let effort_lbl = if m.effort.is_empty() {
            "沿用默认强度".into()
        } else {
            session_effort_label(&m.effort).into()
        };

        let dd_select = |key: &'static str,
                         title: &'static str,
                         val_label: String,
                         current_val: String,
                         options: Vec<(String, String)>,
                         on_pick: std::rc::Rc<dyn Fn(&mut Hub, String)>| {
            let open = open_dd.as_deref() == Some(key);
            let menu_content = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .children(options.into_iter().enumerate().map(|(idx, (v, l))| {
                    let cb = on_pick.clone();
                    let is_sel = v == current_val;
                    ui::dropdown_option(
                        SharedString::from(format!("sm-opt-{key}-{idx}")),
                        l,
                        is_sel,
                        btn,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        cb(this, v.clone());
                        if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                            m.open_dropdown = None;
                        }
                        cx.notify();
                    }))
                }))
                .into_any_element();

            div()
                .relative()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(title))
                .child(
                    div()
                        .id(SharedString::from(format!("sm-dd-{key}")))
                        .h(px(34.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .bg(rgba(0xffffff73))
                        .border_1()
                        .border_color(if open { btn.into() } else { rgba(LINE) })
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .text_color(rgba(INK))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                m.open_dropdown = if m.open_dropdown.as_deref() == Some(key) {
                                    None
                                } else {
                                    Some(key.into())
                                };
                            }
                            cx.notify();
                        }))
                        .child(div().flex_1().min_w_0().truncate().child(val_label))
                        .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                )
                .when(open, |d| {
                    d.child(ui::dropdown_overlay(
                        SharedString::from(format!("sm-dd-menu-{key}")),
                        58.,
                        280.,
                        200.,
                        menu_content,
                    ))
                })
        };

        let member_opts: Vec<(String, String)> = m
            .members
            .iter()
            .map(|id| (id.clone(), self.member_name(id)))
            .collect();
        let mut model_opts: Vec<(String, String)> = vec![(String::new(), default_model_label)];
        for item in &models {
            if providers.len() <= 1
                || item.provider_id.as_deref().unwrap_or("__default__") == m.provider
            {
                model_opts.push((
                    item.id.clone(),
                    if item.name.is_empty() { item.id.clone() } else { item.name.clone() },
                ));
            }
        }
        if !m.model.is_empty() && !model_opts.iter().any(|(id, _)| id == &m.model) {
            model_opts.push((
                m.model.clone(),
                format!("{} · 当前目录不可用", m.model),
            ));
        }
        let effort_opts: Vec<(String, String)> =
            std::iter::once((String::new(), "沿用默认强度".into()))
                .chain(
                    efforts
                        .into_iter()
                        .map(|e| {
                            let lbl = session_effort_label(&e).to_string();
                            (e, lbl)
                        }),
                )
                .collect();

        let cid_reopen = m.conversation_id.clone();
        let aid_conn = aid.clone();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(member_opts.len() > 1, |d| {
                d.child(dd_select(
                    "agent",
                    "会话成员",
                    self.member_name(&aid),
                    aid.clone(),
                    member_opts,
                    std::rc::Rc::new(|this, val| {
                        let cid = match this.dialogs.active.as_ref() {
                            Some(ActiveDialog::SessionModel(m)) => m.conversation_id.clone(),
                            _ => return,
                        };
                        if let Some(d) = this.detail.as_ref().filter(|d| d.conversation.id == cid) {
                            let s = d.sessions.iter().find(|s| s.agent_id == val).cloned().unwrap_or_default();
                            let base = base_agent(&val);
                            let models = this.runtimes.get(base).map(|r| r.models.clone()).unwrap_or_default();
                            let def = this.runtimes.get(base).and_then(|r| r.default_model.clone());
                            let prov = selected_provider(&models, s.model.as_deref().or(def.as_deref()));
                            if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                m.agent_id = val;
                                m.provider = prov;
                                m.model = s.model.unwrap_or_default();
                                m.effort = s.reasoning_effort.unwrap_or_default();
                            }
                        }
                    }),
                ))
            })
            .when(providers.len() > 1, |d| {
                let p_name = providers
                    .iter()
                    .find(|pr| pr.id == m.provider)
                    .map(|pr| pr.name.clone())
                    .unwrap_or_else(|| m.provider.clone());
                let p_opts: Vec<(String, String)> = providers
                    .iter()
                    .map(|pr| (pr.id.clone(), pr.name.clone()))
                    .collect();
                d.child(dd_select(
                    "provider",
                    "提供商",
                    p_name,
                    m.provider.clone(),
                    p_opts,
                    std::rc::Rc::new(|this, val| {
                        let (base, next_model, cur_effort) = match this.dialogs.active.as_ref() {
                            Some(ActiveDialog::SessionModel(m)) => {
                                let base = base_agent(&m.agent_id).to_string();
                                (base, String::new(), m.effort.clone())
                            }
                            _ => return,
                        };
                        let rt = this.runtimes.get(&base);
                        let models = rt.map(|r| r.models.as_slice()).unwrap_or(&[]);
                        let inherited = rt.and_then(|r| r.default_model.as_deref()).unwrap_or("");
                        let target = if next_model.is_empty() { inherited } else { next_model.as_str() };
                        let next_efforts = models
                            .iter()
                            .find(|item| item.id == target)
                            .map(|item| item.efforts.clone())
                            .unwrap_or_else(|| DEFAULT_EFFORTS.iter().map(|s| (*s).to_string()).collect());
                        let kept_effort = retain_compatible_effort(&cur_effort, &next_efforts);
                        if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                            m.provider = val;
                            m.model.clear();
                            m.effort = kept_effort;
                        }
                    }),
                ))
            })
            .child(dd_select(
                "model",
                "模型",
                model_label,
                m.model.clone(),
                model_opts,
                std::rc::Rc::new(|this, val| {
                    let (base, cur_effort) = match this.dialogs.active.as_ref() {
                        Some(ActiveDialog::SessionModel(m)) => (
                            base_agent(&m.agent_id).to_string(),
                            m.effort.clone(),
                        ),
                        _ => return,
                    };
                    let rt = this.runtimes.get(&base);
                    let models = rt.map(|r| r.models.as_slice()).unwrap_or(&[]);
                    let inherited = rt.and_then(|r| r.default_model.as_deref()).unwrap_or("");
                    let target = if val.is_empty() { inherited } else { val.as_str() };
                    let next_efforts = models
                        .iter()
                        .find(|item| item.id == target)
                        .map(|item| item.efforts.clone())
                        .unwrap_or_else(|| DEFAULT_EFFORTS.iter().map(|s| (*s).to_string()).collect());
                    let kept_effort = retain_compatible_effort(&cur_effort, &next_efforts);
                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                        m.model = val;
                        m.effort = kept_effort;
                    }
                }),
            ))
            .child(dd_select(
                "effort",
                "思考强度",
                effort_lbl,
                m.effort.clone(),
                effort_opts,
                std::rc::Rc::new(|this, val| {
                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                        m.effort = val;
                    }
                }),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .line_height(px(17.))
                            .text_color(rgb(0x8a90a8))
                            .child(if connected {
                                "选项来自本机成员模型目录；从下一条消息开始使用。"
                            } else {
                                "如果这个会话还没连过，选模型时可能看不到目录；可以直接「连接并读取模型」，也可以只保存配置，连接后再核对。"
                            }),
                    )
                    .when(!connected, |d| {
                        d.child(
                            modal_secondary_button(
                                "sm-connect-btn",
                                if connecting { "正在连接…" } else { "连接并读取模型" },
                                connecting || busy,
                            )
                            .when(!connecting && !busy, |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                        if m.connecting {
                                            return;
                                        }
                                        m.connecting = true;
                                        m.error.clear();
                                    }
                                    cx.notify();
                                    let task = invoke::<RuntimeSnapshot>(
                                        cx,
                                        format!("connect_{}", harness_key(&aid_conn)),
                                        json!({}),
                                    );
                                    let aid_c = aid_conn.clone();
                                    let cid_c = cid_reopen.clone();
                                    cx.spawn_in(window, async move |this, cx| {
                                        let res = task.await;
                                        let _ = this.update_in(cx, |this, window, cx| {
                                            let base = base_agent(&aid_c).to_string();
                                            match res {
                                                Ok(snap) => {
                                                    this.adopt_runtime(&base, snap, cx);
                                                    this.open_session_model_modal(cid_c, Some(aid_c), window, cx);
                                                }
                                                Err(e) => {
                                                    remember_pick(&base, true);
                                                    let msg = ui::relabel(&e, &this.leader);
                                                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                                        m.connecting = false;
                                                        m.error = msg.clone();
                                                    }
                                                    this.toast(msg, true, cx);
                                                    cx.notify();
                                                }
                                            }
                                        });
                                    })
                                    .detach();
                                }))
                            }),
                        )
                    }),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(13.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        modal_secondary_button("sm-reset-btn", "恢复默认", busy)
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                        m.model.clear();
                                        m.effort.clear();
                                    }
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(
                        modal_primary_icon_button(
                            "sm-save-btn",
                            btn,
                            "check",
                            if busy { "保存中…" } else { "保存设置" },
                            busy || archived,
                        )
                        .when(!busy && !archived, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.save_session_model_cmd(window, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "session-model-modal",
            480.,
            "会话模型设置".into(),
            "每位成员分别保存，从下一条消息开始使用。".into(),
            body,
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        discussion_busy, folder_basename, insert_extra_seat_row, load_discussion_prefs,
        rebuild_binding_picker_rows, retain_compatible_effort, session_effort_label,
        validate_and_build_create_args, NewConvKind,
    };
    use crate::types::Discussion;

    #[test]
    fn discussion_busy_state_machine() {
        let mut d = Discussion {
            status: "running".into(),
            ..Default::default()
        };
        assert!(discussion_busy(Some(&d)));
        d.status = "cancelling".into();
        assert!(discussion_busy(Some(&d)));
        d.status = "completed".into();
        assert!(!discussion_busy(Some(&d)));
        assert!(!discussion_busy(None));
        assert_eq!(NewConvKind::Direct.api_kind(), "direct");
        assert_eq!(NewConvKind::Group.api_kind(), "group");
    }

    #[test]
    fn create_conversation_args_validation_and_assembly() {
        assert!(validate_and_build_create_args(
            NewConvKind::Direct,
            "  ",
            &["codex-win".into()],
        )
        .is_err());
        assert!(validate_and_build_create_args(
            NewConvKind::Direct,
            "私聊",
            &["codex-win".into(), "claude-win".into()],
        )
        .is_err());

        let direct = validate_and_build_create_args(
            NewConvKind::Direct,
            " 代码评审 ",
            &["codex-win".into()],
        )
        .unwrap();
        assert_eq!(direct["title"], "代码评审");
        assert_eq!(direct["kind"], "direct");
        assert_eq!(direct["members"][0], "codex-win");

        let group = validate_and_build_create_args(
            NewConvKind::Group,
            "架构讨论",
            &["hermes-win".into(), "codex-win".into()],
        )
        .unwrap();
        assert_eq!(group["kind"], "group");
        assert_eq!(group["members"].as_array().unwrap().len(), 2);

        let too_many: Vec<String> = (0..6).map(|i| format!("a{i}")).collect();
        assert!(validate_and_build_create_args(NewConvKind::Group, "太多", &too_many).is_err());
    }

    #[test]
    fn binding_picker_rows_preserve_and_cap_extra_seats() {
        let members = vec!["claude-win".to_string(), "codex-win".to_string()];
        let mut seq = 0usize;
        let mut rows = rebuild_binding_picker_rows(&[], &members, "claude-win", &mut seq);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].agent_id, "claude-win-brain");

        let codex_key = rows[2].row_key.clone();
        for _ in 0..3 {
            assert!(insert_extra_seat_row(&mut rows, &codex_key, &mut seq));
        }
        assert!(!insert_extra_seat_row(&mut rows, &codex_key, &mut seq));
        assert_eq!(rows.iter().filter(|r| r.is_seat && r.agent_id == "codex-win").count(), 3);

        rows[1].picked = true;
        let rebuilt = rebuild_binding_picker_rows(&rows, &members, "codex-win", &mut seq);
        assert_eq!(rebuilt[0].agent_id, "codex-win-brain");
        assert!(!rebuilt[0].picked, "新行默认沿用现有会话，提交时不动");
        assert!(rebuilt.iter().find(|r| r.agent_id == "claude-win").unwrap().picked, "换主脑不丢已选");
        assert_eq!(rebuilt.iter().filter(|r| r.is_seat && r.agent_id == "codex-win").count(), 3);
    }

    #[test]
    fn session_effort_helpers_preserve_compatible_values() {
        assert_eq!(session_effort_label("none"), "关闭思考");
        assert_eq!(session_effort_label("off"), "关闭思考");
        assert_eq!(session_effort_label("high"), "高");
        let supported = vec!["low".into(), "high".into()];
        assert_eq!(retain_compatible_effort("high", &supported), "high");
        assert_eq!(retain_compatible_effort("xhigh", &supported), "");
    }

    #[test]
    fn folder_basename_and_discussion_prefs_roundtrip() {
        // 讨论偏好也存进程级 prefs：隔离到一次性目录，别读真实用户目录里的同名键。
        let _prefs = crate::prefs::testing::IsolatedPrefs::new("discussion");
        assert_eq!(folder_basename(r"D:\AI\tongxi\"), "tongxi");
        assert_eq!(folder_basename("/home/user/repo"), "repo");

        let members = vec!["codex-win".into(), "claude-win".into(), "albion-wsl".into()];
        let defaults = load_discussion_prefs("nonexistent-test-id-1234", &members);
        assert_eq!(defaults.rounds, 1);
        assert_eq!(defaults.participants, vec!["codex-win", "claude-win"]);

        // 存下来的选择能读回来，且只影响这个会话。
        let saved = super::DiscussionPrefs {
            participants: vec!["codex-win".into()],
            rounds: 3,
        };
        super::save_discussion_prefs("roundtrip-test-id", &saved);
        let loaded = load_discussion_prefs("roundtrip-test-id", &members);
        assert_eq!(loaded.rounds, 3);
        assert_eq!(loaded.participants, vec!["codex-win"]);
        assert_eq!(
            load_discussion_prefs("another-test-id", &members).rounds,
            1
        );
    }
}
