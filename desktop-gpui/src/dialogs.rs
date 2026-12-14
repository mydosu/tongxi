//! 弹窗族与会话菜单：src/main.ts (showCreate / showConversationActions / confirmDeleteConversation /
//! installConversationMenu / renderDiscussionControls / showModelSettings) + src/project_ui.ts (bindingDialog)
//! 的 GPUI 一比一迁移。

use std::collections::HashSet;

use gpui_kit::{
    component::input::{Input, InputEvent, InputState},
    prelude::FluentBuilder as _,
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    harness_key,
    inquiries::ld,
    member_panel::{effort_label, model_providers, panel_secondary_button, selected_provider},
    native_sessions::{default_coordinator, plain_path, PROJECT_AGENTS},
    prefs,
    services_page::is_desktop_only_error,
    transport::invoke,
    types::{Conversation, ConversationDetail, Discussion, Project, RoleChoice, RuntimeSnapshot},
    ui::{self, icon, primary_button, text_button, ACCENT2, INK, LINE},
    Filter, Hub, Screen,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewConvKind {
    Direct,
    Group,
    ProjectGroup,
}

impl NewConvKind {
    pub fn api_kind(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Group | Self::ProjectGroup => "group",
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

/// 校验新建会话表单输入并拼装 `create_conversation` 参数。
pub fn validate_and_build_create_args(
    kind: NewConvKind,
    title: &str,
    members: &[String],
    project_name: &str,
    project_root: &str,
    selected_existing_project: Option<&str>,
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
    if kind == NewConvKind::ProjectGroup && selected_existing_project.is_none() {
        if project_name.trim().is_empty() {
            return Err("请填写项目名称".into());
        }
        if project_root.trim().is_empty() {
            return Err("请填写或选择项目目录".into());
        }
    }
    Ok(json!({
        "title": title,
        "kind": kind.api_kind(),
        "members": members,
    }))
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
    pub selected_members: HashSet<String>,
    /// 项目群专属字段
    pub projects: Vec<Project>,
    pub selected_project_id: Option<String>,
    pub project_dropdown_open: bool,
    pub project_name_input: Entity<InputState>,
    pub project_root_input: Entity<InputState>,
    pub _root_sub: Subscription,
    pub coordinator: String,
    pub coordinator_dropdown_open: bool,
    pub summary_enabled: bool,
    pub folder_hint: String,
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
    pub coordinator: String,
    pub coordinator_dropdown_open: bool,
    pub saved_coordinator: Option<RoleChoice>,
    pub summary_enabled: bool,
    pub release_armed: bool,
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
        let project_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如：个人工具箱"));
        let project_root_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("粘贴项目目录路径，或点「选择…」"));
        let pname_for_sub = project_name_input.clone();
        let title_for_sub = title_input.clone();
        let root_sub = cx.subscribe_in(&project_root_input, window, move |_, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let base = folder_basename(&state.read(cx).value());
                if !base.is_empty() {
                    if pname_for_sub.read(cx).value().trim().is_empty() {
                        pname_for_sub.update(cx, |s, cx| s.set_value(base.clone(), window, cx));
                    }
                    if title_for_sub.read(cx).value().trim().is_empty() {
                        title_for_sub.update(cx, |s, cx| s.set_value(base, window, cx));
                    }
                }
            }
        });

        let selected_members = Self::default_members_for_kind(kind);
        let members_vec: Vec<String> = selected_members.iter().cloned().collect();
        let coordinator = default_coordinator(&members_vec, None);

        self.dialogs.active = Some(ActiveDialog::NewConversation(NewConversationModal {
            kind,
            title_input,
            selected_members,
            projects: Vec::new(),
            selected_project_id: None,
            project_dropdown_open: false,
            project_name_input,
            project_root_input,
            _root_sub: root_sub,
            coordinator,
            coordinator_dropdown_open: false,
            summary_enabled: false,
            folder_hint: String::new(),
            busy: false,
            error: String::new(),
        }));
        cx.notify();

        let task = invoke::<Vec<Project>>(cx, "list_projects", json!({}));
        cx.spawn(async move |this, cx| {
            if let Ok(list) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                        m.projects = list;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn default_members_for_kind(kind: NewConvKind) -> HashSet<String> {
        match kind {
            NewConvKind::Direct => ["codex-win"].into_iter().map(String::from).collect(),
            NewConvKind::Group | NewConvKind::ProjectGroup => ["hermes-win", "codex-win", "dsh-win"]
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
                    pname_sub.update(cx, |s, cx| s.set_value(base, window, cx));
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
            coordinator,
            coordinator_dropdown_open: false,
            saved_coordinator,
            summary_enabled,
            release_armed: false,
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
                        }
                        cx.notify();
                    }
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
        self.dialogs.active = Some(ActiveDialog::ConversationActions(ConversationActionsModal {
            conversation,
            has_project,
            project_name,
            summary_enabled,
            title_input,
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let Some(d) = self.detail.as_ref().filter(|d| d.conversation.id == conv_id).cloned() else {
            return;
        };
        if d.project.is_some() {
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
            busy: false,
            error: String::new(),
        }));
        cx.notify();
    }

    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialogs.active = None;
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
        let pname = m.project_name_input.read(cx).value().to_string();
        let proot = m.project_root_input.read(cx).value().to_string();
        let existing_pid = m.selected_project_id.clone();
        let coordinator = m.coordinator.clone();
        let summary_enabled = m.summary_enabled;

        let all_pool: Vec<String> = match kind {
            NewConvKind::ProjectGroup => PROJECT_AGENTS.iter().map(|s| (*s).to_string()).collect(),
            _ => self.agents.iter().map(|a| a.id.clone()).collect(),
        };
        let members: Vec<String> = all_pool
            .into_iter()
            .filter(|id| m.selected_members.contains(id))
            .collect();

        let args = match validate_and_build_create_args(
            kind,
            &title,
            &members,
            &pname,
            &proot,
            existing_pid.as_deref(),
        ) {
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

        if kind == NewConvKind::ProjectGroup {
            let register_task = if existing_pid.is_none() {
                Some(invoke::<Project>(
                    cx,
                    "register_project",
                    json!({ "name": pname.trim(), "root": proot.trim() }),
                ))
            } else {
                None
            };
            let create_task = invoke::<Conversation>(cx, "create_conversation", args);
            cx.spawn_in(window, async move |this, cx| {
                let res: Result<Conversation, String> = async {
                    let project_id = match (existing_pid, register_task) {
                        (Some(id), _) => id,
                        (None, Some(rt)) => rt.await?.id,
                        _ => return Err("缺少项目信息".into()),
                    };
                    let conv = create_task.await?;
                    // 建群后立刻绑定项目、摘要和主脑
                    let bind_res = this
                        .update(cx, |_, cx| {
                            invoke::<()>(
                                cx,
                                "bind_project",
                                json!({ "conversationId": conv.id, "projectId": project_id }),
                            )
                        })
                        .map_err(|_| "窗口已关闭".to_string())?
                        .await;
                    bind_res?;

                    if summary_enabled {
                        let sum_res = this
                            .update(cx, |_, cx| {
                                invoke::<Project>(
                                    cx,
                                    "set_project_summary",
                                    json!({ "projectId": project_id, "enabled": true }),
                                )
                            })
                            .map_err(|_| "窗口已关闭".to_string())?
                            .await;
                        sum_res?;
                    }

                    if !coordinator.is_empty() {
                        let coord_res = this
                            .update(cx, |_, cx| {
                                invoke::<ConversationDetail>(
                                    cx,
                                    "set_project_coordinator",
                                    json!({
                                        "conversationId": conv.id,
                                        "coordinator": { "agent": coordinator, "model": null, "effort": null },
                                    }),
                                )
                            })
                            .map_err(|_| "窗口已关闭".to_string())?
                            .await;
                        coord_res?;
                    }
                    Ok(conv)
                }
                .await;

                let _ = this.update_in(cx, |this, window, cx| match res {
                    Ok(conv) => {
                        this.dialogs.active = None;
                        this.archived_filter = false;
                        this.filter = Filter::All;
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        this.refresh_list(false, window, cx);
                        this.select_conversation(conv.id, window, cx);
                        this.toast("新的项目群已创建", false, cx);
                    }
                    Err(e) => {
                        if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                            m.busy = false;
                            m.error = e;
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            let task = invoke::<Conversation>(cx, "create_conversation", args);
            cx.spawn_in(window, async move |this, cx| {
                let res = task.await;
                let _ = this.update_in(cx, |this, window, cx| match res {
                    Ok(conv) => {
                        this.dialogs.active = None;
                        this.archived_filter = false;
                        this.filter = Filter::All;
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        this.refresh_list(false, window, cx);
                        this.select_conversation(conv.id, window, cx);
                        this.toast("新的会话已创建", false, cx);
                    }
                    Err(e) => {
                        if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                            m.busy = false;
                            m.error = e;
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn pick_folder_for_dialog(&mut self, for_binding: bool, window: &mut Window, cx: &mut Context<Self>) {
        let start = match self.dialogs.active.as_ref() {
            Some(ActiveDialog::NewConversation(m)) if !for_binding => {
                Some(m.project_root_input.read(cx).value().trim().to_string())
            }
            Some(ActiveDialog::ProjectBinding(m)) if for_binding => {
                Some(m.project_root_input.read(cx).value().trim().to_string())
            }
            _ => None,
        }
        .filter(|s| !s.is_empty());

        let task = invoke::<Option<String>>(
            cx,
            "pick_folder",
            json!({ "title": "选择项目目录", "start": start }),
        );
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(Some(path)) => match this.dialogs_mut_root(for_binding) {
                        Some((root_inp, name_inp, hint)) => {
                            *hint = String::new();
                            root_inp.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
                            if name_inp.read(cx).value().trim().is_empty() {
                                let base = folder_basename(&path);
                                if !base.is_empty() {
                                    name_inp.update(cx, |s, cx| s.set_value(base, window, cx));
                                }
                            }
                        }
                        None => {}
                    },
                    Ok(None) => {}
                    Err(e) => {
                        let msg = if is_desktop_only_error(&e) {
                            "桌面系统选文件夹将在进程内核心接通后支持，请直接手填项目目录路径。".to_string()
                        } else {
                            e
                        };
                        if let Some((_, _, hint)) = this.dialogs_mut_root(for_binding) {
                            *hint = msg;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn dialogs_mut_root(
        &mut self,
        for_binding: bool,
    ) -> Option<(Entity<InputState>, Entity<InputState>, &mut String)> {
        match self.dialogs.active.as_mut()? {
            ActiveDialog::NewConversation(m) if !for_binding => Some((
                m.project_root_input.clone(),
                m.project_name_input.clone(),
                &mut m.folder_hint,
            )),
            ActiveDialog::ProjectBinding(m) if for_binding => Some((
                m.project_root_input.clone(),
                m.project_name_input.clone(),
                &mut m.folder_hint,
            )),
            _ => None,
        }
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
            let res: Result<(), String> = async {
                let project_id = if unbind {
                    None
                } else if let Some(pid) = selected_pid {
                    Some(pid)
                } else if let Some(rt) = reg_task {
                    Some(rt.await?.id)
                } else {
                    None
                };
                this.update(cx, |_, cx| {
                    invoke::<()>(
                        cx,
                        "bind_project",
                        json!({ "conversationId": cid, "projectId": project_id }),
                    )
                })
                .map_err(|_| "窗口已关闭".to_string())?
                .await?;

                if let Some(pid) = project_id {
                    this.update(cx, |_, cx| {
                        invoke::<Project>(
                            cx,
                            "set_project_summary",
                            json!({ "projectId": pid, "enabled": summary_enabled }),
                        )
                    })
                    .map_err(|_| "窗口已关闭".to_string())?
                    .await?;

                    if choosing_new_or_different && had_members && !coordinator.is_empty() {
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
                }
                Ok(())
            }
            .await;

            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(()) => {
                    this.dialogs.active = None;
                    this.refresh_list(false, window, cx);
                    if this.selected.as_deref() == Some(&cid) && this.screen == Screen::Chat {
                        this.select_conversation(cid.clone(), window, cx);
                    }
                    if this.member_panel.open && this.member_panel.conversation_id == cid {
                        this.open_member_panel(cid, window, cx);
                    }
                    this.toast("项目绑定已更新", false, cx);
                }
                Err(e) => {
                    if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = e;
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
                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                    m.busy = false;
                    m.release_armed = false;
                    match res {
                        Ok(list) => {
                            m.projects = list;
                            m.selected_project_id = None;
                            if let Some(rel) = released {
                                let root = plain_path(&rel.root).to_string();
                                m.project_root_input.update(cx, |s, cx| s.set_value(root, window, cx));
                            }
                            m.error.clear();
                        }
                        Err(e) => m.error = e,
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
                    this.dialogs.active = None;
                    this.refresh_list(false, window, cx);
                    if this.selected.as_deref() == Some(&cid) && this.screen == Screen::Chat {
                        this.select_conversation(cid, window, cx);
                    }
                    this.toast("会话名称已更新", false, cx);
                }
                Err(e) => {
                    if let Some(ActiveDialog::ConversationActions(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = e;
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
                    prefs::set(&format!("hub.draft.{cid}"), "");
                    this.dialogs.active = None;
                    if this.member_panel.conversation_id == cid {
                        this.close_member_panel(cx);
                    }
                    if this.selected.as_deref() == Some(&cid) {
                        this.detail = None;
                        this.room = None;
                        this.selected = None;
                        prefs::set("hub.selected", "");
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
                    if e.contains("会话不存在") {
                        this.dialogs.active = None;
                        this.refresh_list(false, window, cx);
                        this.toast("会话已不存在，已从列表移除", false, cx);
                        return;
                    }
                    if let Some(ActiveDialog::DeleteConfirm(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = e;
                    }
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
            for (id, t) in tasks {
                if let Ok(snap) = t.await {
                    let _ = this.update(cx, |this, cx| {
                        this.adopt_runtime(&id, snap, cx);
                    });
                }
            }
            let _ = this.update(cx, |this, cx| {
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
                if let Some(ActiveDialog::GroupDiscussion(m)) = this.dialogs.active.as_mut() {
                    m.busy = false;
                    match res {
                        Ok(d) => {
                            m.discussion = Some(d.clone());
                            this.adopt_discussion(d, cx);
                        }
                        Err(e) => m.error = e,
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
                    this.dialogs.active = None;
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
                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                        m.busy = false;
                        m.error = e;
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
                            blur_radius: px(28.),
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
        &self,
        id: &'static str,
        max_w: f32,
        title: String,
        subtitle: String,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x403e6433))
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-card")))
                    .w_full()
                    .max_w(px(max_w))
                    .max_h(px(680.))
                    .overflow_y_scroll()
                    .rounded(px(18.))
                    .bg(rgba(0xfbfbffeb))
                    .border_1()
                    .border_color(rgba(LINE))
                    .shadow(vec![BoxShadow {
                        color: rgba(0x464a821a).into(),
                        offset: point(px(0.), px(12.)),
                        blur_radius: px(32.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .p(px(26.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(title))
                                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(subtitle)),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id}-close")))
                                    .size(px(30.))
                                    .flex_none()
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(16.))
                                    .text_color(rgb(0x666d8c))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(rgba(0xffffffcc)))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                                    .child("×"),
                            ),
                    )
                    .child(body),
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
        let project_name_input = m.project_name_input.clone();
        let project_root_input = m.project_root_input.clone();
        let selected_members = m.selected_members.clone();
        let selected_pid = m.selected_project_id.clone();
        let projects = m.projects.clone();
        let coordinator = m.coordinator.clone();
        let summary_enabled = m.summary_enabled;
        let folder_hint = m.folder_hint.clone();
        let proj_dd_open = m.project_dropdown_open;
        let coord_dd_open = m.coordinator_dropdown_open;

        let kind_tabs = div()
            .p(px(3.))
            .rounded(px(10.))
            .bg(rgba(0xffffff80))
            .flex()
            .gap(px(4.))
            .children([
                (NewConvKind::Direct, "chat", "私聊"),
                (NewConvKind::Group, "group", "普通群聊"),
                (NewConvKind::ProjectGroup, "settings", "项目群"),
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
                                blur_radius: px(6.),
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
                                let members_vec: Vec<String> = m.selected_members.iter().cloned().collect();
                                m.coordinator = default_coordinator(&members_vec, None);
                                m.error.clear();
                            }
                            cx.notify();
                        }
                    }))
                    .child(icon(ic, 14., if on { rgba(INK) } else { rgb(0x666d8c).into() }))
                    .child(lbl)
            }));

        let member_pool: Vec<crate::types::Agent> = if kind == NewConvKind::ProjectGroup {
            PROJECT_AGENTS
                .iter()
                .filter_map(|id| self.agents.iter().find(|a| &a.id == id).cloned())
                .collect()
        } else {
            self.agents.clone()
        };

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
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(if checked { btn.opacity(0.14) } else { rgba(0xffffff73).into() })
                    .border_1()
                    .border_color(if checked { btn.opacity(0.4) } else { rgba(LINE).into() })
                    .flex()
                    .items_center()
                    .gap(px(10.))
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
                            let cur: Vec<String> = m.selected_members.iter().cloned().collect();
                            if !m.selected_members.contains(&m.coordinator) {
                                m.coordinator = default_coordinator(&cur, None);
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
                    } else {
                        div()
                            .size(px(15.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if checked { btn } else { rgb(0xb0b7c8).into() })
                            .bg(if checked { btn } else { transparent_black() })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .text_color(white())
                            .when(checked, |d| d.child("✓"))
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

        let project_extra = if kind == NewConvKind::ProjectGroup {
            let selected_proj_name = selected_pid
                .as_ref()
                .and_then(|pid| projects.iter().find(|p| &p.id == pid))
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "登记新项目".into());
            let selected_proj_root = selected_pid
                .as_ref()
                .and_then(|pid| projects.iter().find(|p| &p.id == pid))
                .map(|p| plain_path(&p.root).to_string());
            let checked_list: Vec<String> = PROJECT_AGENTS
                .iter()
                .filter(|id| selected_members.contains(**id))
                .map(|s| (*s).to_string())
                .collect();
            let coord_name = if coordinator.is_empty() {
                "请选择主脑".into()
            } else {
                self.global_name(&coordinator)
            };

            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("项目绑定"))
                            .child(
                                div()
                                    .id("new-proj-choice")
                                    .h(px(34.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .bg(rgba(0xffffff73))
                                    .border_1()
                                    .border_color(rgba(LINE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(12.5))
                                    .text_color(rgba(INK))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                                            m.project_dropdown_open = !m.project_dropdown_open;
                                            m.coordinator_dropdown_open = false;
                                            cx.notify();
                                        }
                                    }))
                                    .child(selected_proj_name)
                                    .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                            )
                            .when(proj_dd_open, |d| {
                                d.child(
                                    div()
                                        .p(px(4.))
                                        .rounded(px(10.))
                                        .bg(rgba(0xfbfbfffa))
                                        .border_1()
                                        .border_color(rgba(LINE))
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .id("new-proj-opt-new")
                                                .px(px(8.))
                                                .py(px(6.))
                                                .rounded(px(6.))
                                                .text_size(px(12.))
                                                .cursor_pointer()
                                                .hover(|d| d.bg(rgba(0xa598d81f)))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                                                        m.selected_project_id = None;
                                                        m.project_dropdown_open = false;
                                                    }
                                                    cx.notify();
                                                }))
                                                .child("登记新项目"),
                                        )
                                        .children(projects.iter().enumerate().map(|(idx, pr)| {
                                            let pid = pr.id.clone();
                                            div()
                                                .id(("new-proj-opt", idx))
                                                .px(px(8.))
                                                .py(px(6.))
                                                .rounded(px(6.))
                                                .text_size(px(12.))
                                                .cursor_pointer()
                                                .hover(|d| d.bg(rgba(0xa598d81f)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                                                        m.selected_project_id = Some(pid.clone());
                                                        m.project_dropdown_open = false;
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(format!("{} · {}", pr.name, plain_path(&pr.root)))
                                        })),
                                )
                            }),
                    )
                    .when_some(selected_proj_root, |d, root| {
                        d.child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child(format!("目录：{root}")))
                    })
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
                                        .child(div().flex_1().min_w_0().child(Input::new(&project_name_input).appearance(false).text_size(px(12.5)))),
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
                                                .child(div().flex_1().min_w_0().child(Input::new(&project_root_input).appearance(false).text_size(px(12.5)))),
                                        )
                                        .child(
                                            panel_secondary_button("new-conv-pick-folder", btn, "选择…", busy)
                                                .h(px(34.))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.pick_folder_for_dialog(false, window, cx);
                                                })),
                                        ),
                                )
                                .when(!folder_hint.is_empty(), |d| {
                                    d.child(div().text_size(px(11.5)).text_color(rgb(0x9a6d28)).child(folder_hint))
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(format!("{}由谁当", ld(&self.leader, false, true))))
                            .child(
                                div()
                                    .id("new-proj-coord")
                                    .h(px(34.))
                                    .px(px(10.))
                                    .rounded(px(8.))
                                    .bg(rgba(0xffffff73))
                                    .border_1()
                                    .border_color(rgba(LINE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(12.5))
                                    .text_color(rgba(INK))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                                            m.coordinator_dropdown_open = !m.coordinator_dropdown_open;
                                            m.project_dropdown_open = false;
                                            cx.notify();
                                        }
                                    }))
                                    .child(coord_name)
                                    .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                            )
                            .when(coord_dd_open, |d| {
                                d.child(
                                    div()
                                        .p(px(4.))
                                        .rounded(px(10.))
                                        .bg(rgba(0xfbfbfffa))
                                        .border_1()
                                        .border_color(rgba(LINE))
                                        .flex()
                                        .flex_col()
                                        .children(checked_list.into_iter().enumerate().map(|(idx, id)| {
                                            let name = self.global_name(&id);
                                            div()
                                                .id(("new-proj-coord-opt", idx))
                                                .px(px(8.))
                                                .py(px(6.))
                                                .rounded(px(6.))
                                                .text_size(px(12.))
                                                .cursor_pointer()
                                                .hover(|d| d.bg(rgba(0xa598d81f)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                                                        m.coordinator = id.clone();
                                                        m.coordinator_dropdown_open = false;
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(name)
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("new-proj-summary")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ActiveDialog::NewConversation(m)) = this.dialogs.active.as_mut() {
                                    m.summary_enabled = !m.summary_enabled;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .size(px(15.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(if summary_enabled { btn } else { rgb(0xb0b7c8).into() })
                                    .bg(if summary_enabled { btn } else { transparent_black() })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.))
                                    .text_color(white())
                                    .when(summary_enabled, |d| d.child("✓")),
                            )
                            .child(div().text_size(px(12.)).text_color(rgba(INK)).child("将此项目开发摘要共享给陪伴")),
                    ),
            )
        } else {
            None
        };

        let member_hint = match kind {
            NewConvKind::Direct => "选择一位成员",
            NewConvKind::Group => "选择一至五位成员（同一成员在项目里多开的会话也算成员）",
            NewConvKind::ProjectGroup => "选择参与项目的成员（至少一位）",
        };

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(kind_tabs)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("会话名称"))
                    .child(
                        div()
                            .h(px(36.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(Input::new(&title_input).appearance(false).text_size(px(13.)))),
                    ),
            )
            .children(project_extra)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(member_hint))
                    .child(
                        div()
                            .id("new-conv-members")
                            .max_h(px(210.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .children(member_rows),
                    ),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child("现有会话与私人记忆保持独立"))
                    .child(
                        primary_button("new-conv-submit", btn, if busy { "创建中…" } else { "创建会话" }, busy)
                            .h(px(34.))
                            .rounded(px(8.))
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| this.submit_new_conversation(window, cx)))
                            }),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "new-conv-modal",
            540.,
            "新建会话".into(),
            "选择对话成员，为这个话题留一个独立空间。".into(),
            body,
            cx,
        ))
    }

    fn render_project_binding_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::ProjectBinding(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let busy = m.busy;
        let err = m.error.clone();
        let projects = m.projects.clone();
        let selected_pid = m.selected_project_id.clone();
        let current_proj = m.current_project.clone();
        let dd_open = m.project_dropdown_open;
        let coord_open = m.coordinator_dropdown_open;
        let coordinator = m.coordinator.clone();
        let members = m.members.clone();
        let summary_enabled = m.summary_enabled;
        let release_armed = m.release_armed;
        let folder_hint = m.folder_hint.clone();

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
        let can_release = selected_pid.is_some()
            && current_proj.as_ref().is_none_or(|cp| selected_pid.as_deref() != Some(cp.id.as_str()));

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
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
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(rgba(INK))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                    m.project_dropdown_open = !m.project_dropdown_open;
                                    m.coordinator_dropdown_open = false;
                                    cx.notify();
                                }
                            }))
                            .child(selected_label)
                            .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                    )
                    .when(dd_open, |d| {
                        d.child(
                            div()
                                .p(px(4.))
                                .rounded(px(10.))
                                .bg(rgba(0xfbfbfffa))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .id("bind-proj-opt-new")
                                        .px(px(8.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xa598d81f)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                                m.selected_project_id = None;
                                                m.summary_enabled = false;
                                                m.release_armed = false;
                                                m.project_dropdown_open = false;
                                            }
                                            cx.notify();
                                        }))
                                        .child("登记新项目"),
                                )
                                .children(projects.into_iter().enumerate().map(|(idx, pr)| {
                                    let pid = pr.id.clone();
                                    let se = pr.summary_enabled;
                                    div()
                                        .id(("bind-proj-opt", idx))
                                        .px(px(8.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xa598d81f)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                                m.selected_project_id = Some(pid.clone());
                                                m.summary_enabled = se;
                                                m.release_armed = false;
                                                m.project_dropdown_open = false;
                                            }
                                            cx.notify();
                                        }))
                                        .child(pr.name)
                                })),
                        )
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
                                .child(div().flex_1().min_w_0().child(Input::new(&m.project_name_input).appearance(false).text_size(px(12.5)))),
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
                                        .child(div().flex_1().min_w_0().child(Input::new(&m.project_root_input).appearance(false).text_size(px(12.5)))),
                                )
                                .child(
                                    panel_secondary_button("bind-pick-folder", btn, "选择…", busy)
                                        .h(px(34.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.pick_folder_for_dialog(true, window, cx);
                                        })),
                                ),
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
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().text_size(px(11.5)).text_color(rgb(0x8a90a8)).truncate().child(selected_info))
                        .when(can_release, |d| {
                            d.child(
                                text_button(
                                    "bind-release-proj",
                                    if release_armed { "再点一次确认解除" } else { "解除登记" },
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.release_selected_project_cmd(window, cx);
                                })),
                            )
                        }),
                )
            })
            .when(!members.is_empty(), |d| {
                let cname = if coordinator.is_empty() {
                    "选择主脑".into()
                } else {
                    self.global_name(&coordinator)
                };
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child(format!("{}由谁当", ld(&self.leader, false, true))))
                        .child(
                            div()
                                .id("bind-coord-choice")
                                .h(px(34.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff73))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.5))
                                .text_color(rgba(INK))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                        m.coordinator_dropdown_open = !m.coordinator_dropdown_open;
                                        m.project_dropdown_open = false;
                                        cx.notify();
                                    }
                                }))
                                .child(cname)
                                .child(div().text_size(px(11.)).text_color(rgba(ACCENT2)).child("⌄")),
                        )
                        .when(coord_open, |d| {
                            d.child(
                                div()
                                    .p(px(4.))
                                    .rounded(px(10.))
                                    .bg(rgba(0xfbfbfffa))
                                    .border_1()
                                    .border_color(rgba(LINE))
                                    .flex()
                                    .flex_col()
                                    .children(members.into_iter().enumerate().map(|(idx, id)| {
                                        let name = self.global_name(&id);
                                        div()
                                            .id(("bind-coord-opt", idx))
                                            .px(px(8.))
                                            .py(px(6.))
                                            .rounded(px(6.))
                                            .text_size(px(12.))
                                            .cursor_pointer()
                                            .hover(|d| d.bg(rgba(0xa598d81f)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(ActiveDialog::ProjectBinding(m)) = this.dialogs.active.as_mut() {
                                                    m.coordinator = id.clone();
                                                    m.coordinator_dropdown_open = false;
                                                }
                                                cx.notify();
                                            }))
                                            .child(name)
                                    })),
                            )
                        }),
                )
            })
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
                    .child(
                        div()
                            .size(px(15.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if summary_enabled { btn } else { rgb(0xb0b7c8).into() })
                            .bg(if summary_enabled { btn } else { transparent_black() })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .text_color(white())
                            .when(summary_enabled, |d| d.child("✓")),
                    )
                    .child(div().text_size(px(12.)).text_color(rgba(INK)).child(format!("将此项目开发摘要共享给{}", self.member_name("albion-wsl")))),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(if current_proj.is_some() {
                        text_button("bind-proj-unbind", "解除绑定")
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
                            .rounded(px(8.))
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
            560.,
            "绑定项目".into(),
            "为当前群聊选择唯一项目目录。若目录还没有 Git 仓库，同席会创建本地仓库和安全基线提交，不会推送。".into(),
            body,
            cx,
        ))
    }

    fn render_conversation_actions_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(ActiveDialog::ConversationActions(m)) = self.dialogs.active.as_ref() else {
            return None;
        };
        let btn = self.btn;
        let conv = m.conversation.clone();
        let cid = conv.id.clone();
        let is_group = conv.kind == "group";
        let busy = m.busy;
        let err = m.error.clone();

        let action_row = |id: &'static str, glyph: &'static str, title: String, note: String, danger: bool| {
            div()
                .id(id)
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(rgba(0xffffff73))
                .border_1()
                .border_color(rgba(LINE))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .hover(|d| d.bg(rgba(0xffffffb3)))
                .child(icon(glyph, 16., if danger { rgb(0xb08271).into() } else { rgba(INK) }))
                .child(div().text_size(px(13.)).text_color(if danger { rgb(0xb08271) } else { rgba(INK) }).child(title))
                .child(div().ml_auto().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child(note))
        };

        let cid_bind = cid.clone();
        let cid_mem = cid.clone();
        let cid_disc = cid.clone();
        let cid_ns = cid.clone();
        let cid_model = cid.clone();
        let conv_arch = conv.clone();
        let cid_del = cid.clone();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("会话名称"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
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
                                    .child(div().flex_1().min_w_0().child(Input::new(&m.title_input).appearance(false).text_size(px(13.)))),
                            )
                            .child(
                                primary_button("actions-save-name", btn, if busy { "保存中…" } else { "保存名称" }, busy)
                                    .h(px(36.))
                                    .rounded(px(8.))
                                    .when(!busy, |d| {
                                        d.on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_rename_from_actions(window, cx);
                                        }))
                                    }),
                            ),
                    ),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(div().h(px(1.)).my(px(4.)).bg(rgba(LINE)))
            .when(is_group, |d| {
                d.child(
                    action_row(
                        "act-bind-proj",
                        "settings",
                        if m.has_project { "项目目录与开发摘要".into() } else { "选择项目目录".into() },
                        if m.has_project {
                            format!(
                                "{} · 摘要{}",
                                m.project_name,
                                if m.summary_enabled { "已共享" } else { "未共享" }
                            )
                        } else {
                            "还没绑定".into()
                        },
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dialogs.active = None;
                        this.open_project_binding(cid_bind.clone(), window, cx);
                    })),
                )
                .child(
                    action_row(
                        "act-members",
                        "group",
                        "管理群聊成员".into(),
                        format!("{} 位成员", conv.members.len()),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dialogs.active = None;
                        this.open_member_panel(cid_mem.clone(), window, cx);
                    })),
                )
                .when(!m.has_project, |d| {
                    d.child(
                        action_row(
                            "act-discussion",
                            "chat",
                            "群聊讨论设置".into(),
                            "参与成员与轮次".into(),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dialogs.active = None;
                            this.open_group_discussion_modal(cid_disc.clone(), window, cx);
                        })),
                    )
                })
            })
            .when(!is_group, |d| {
                d.child(
                    action_row(
                        "act-native-sessions",
                        "history",
                        "接入原生会话".into(),
                        "续接成员已有会话".into(),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dialogs.active = None;
                        this.open_native_sessions(cid_ns.clone(), window, cx);
                    })),
                )
                .child(
                    action_row(
                        "act-session-model",
                        "settings",
                        "会话模型设置".into(),
                        "模型与思考强度".into(),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dialogs.active = None;
                        this.open_session_model_modal(cid_model.clone(), None, window, cx);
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
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dialogs.active = None;
                    this.toggle_archive_conversation(conv_arch.clone(), window, cx);
                })),
            )
            .child(
                action_row(
                    "act-delete",
                    "more",
                    "删除会话".into(),
                    "删除前会再次确认".into(),
                    true,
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

    fn render_delete_confirm_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
            .child(div().text_size(px(13.)).text_color(rgb(0x666d8c)).child("此操作不可撤销。其他会话保持独立。"))
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        panel_secondary_button("del-cancel", self.btn, "保留会话", busy)
                            .h(px(34.))
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    )
                    .child(
                        div()
                            .id("del-confirm")
                            .h(px(34.))
                            .px(px(16.))
                            .rounded(px(8.))
                            .bg(rgb(0xc65b4b))
                            .flex()
                            .items_center()
                            .text_size(px(12.5))
                            .text_color(white())
                            .when(busy, |d| d.opacity(0.55))
                            .when(!busy, |d| {
                                d.cursor_pointer()
                                    .hover(|d| d.bg(rgb(0xb24e3f)))
                                    .on_click(cx.listener(|this, _, window, cx| this.confirm_delete_cmd(window, cx)))
                            })
                            .child(if busy { "删除中…" } else { "确认删除" }),
                    ),
            )
            .into_any_element();

        Some(self.render_modal_shell(
            "delete-confirm-modal",
            440.,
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
                    .child(
                        div()
                            .size(px(15.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if checked { btn } else { rgb(0xb0b7c8).into() })
                            .bg(if checked { btn } else { transparent_black() })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .text_color(white())
                            .when(checked, |d| d.child("✓")),
                    )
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
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("参与讨论的成员"))
            .child(div().flex().flex_col().gap(px(6.)).children(rows))
            .child(
                div()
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
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(rgba(INK))
                            .when(!busy_disc, |d| {
                                d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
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
                        d.child(
                            div()
                                .p(px(4.))
                                .rounded(px(10.))
                                .bg(rgba(0xfbfbfffa))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .flex_col()
                                .children([1u32, 2, 3].into_iter().map(|r| {
                                    let cid_r = cid_rounds.clone();
                                    div()
                                        .id(("disc-round-opt", r as usize))
                                        .px(px(8.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xa598d81f)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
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
                                        .child(format!("{r} 轮"))
                                })),
                        )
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
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        panel_secondary_button(
                            "disc-connect-btn",
                            btn,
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
                                    panel_secondary_button("disc-cancel-btn", btn, "停止讨论", cancel_busy)
                                        .on_click(cx.listener(|this, _, _, cx| this.cancel_discussion_cmd(cx))),
                                )
                            })
                            .child(
                                primary_button("disc-done-btn", btn, "完成", false)
                                    .h(px(32.))
                                    .rounded(px(8.))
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

    fn render_session_model_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
        let busy = m.busy;
        let archived = m.archived;
        let err = m.error.clone();

        let selected_for_effort = if m.model.is_empty() {
            inherited.as_deref().unwrap_or("")
        } else {
            m.model.as_str()
        };
        let efforts: Vec<String> = models
            .iter()
            .find(|item| item.id == selected_for_effort)
            .map(|item| item.efforts.clone())
            .unwrap_or_else(|| {
                ["none", "low", "medium", "high", "xhigh"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            });

        let model_label = if m.model.is_empty() {
            match &inherited {
                Some(dm) => {
                    let dn = models
                        .iter()
                        .find(|x| &x.id == dm)
                        .map(|x| if x.name.is_empty() { x.id.clone() } else { x.name.clone() })
                        .unwrap_or_else(|| dm.clone());
                    format!("沿用本机默认 · {dn}")
                }
                None => "沿用本机默认".into(),
            }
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
            effort_label(&m.effort).into()
        };

        let dd_select = |key: &'static str,
                         title: &'static str,
                         val_label: String,
                         options: Vec<(String, String)>,
                         on_pick: std::rc::Rc<dyn Fn(&mut Hub, String)>| {
            let open = open_dd.as_deref() == Some(key);
            div()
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
                        .border_color(rgba(LINE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .text_color(rgba(INK))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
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
                    d.child(
                        div()
                            .id(SharedString::from(format!("sm-dd-menu-{key}")))
                            .max_h(px(200.))
                            .overflow_y_scroll()
                            .p(px(4.))
                            .rounded(px(10.))
                            .bg(rgba(0xfbfbfffa))
                            .border_1()
                            .border_color(rgba(LINE))
                            .flex()
                            .flex_col()
                            .children(options.into_iter().enumerate().map(|(idx, (v, l))| {
                                let cb = on_pick.clone();
                                div()
                                    .id(SharedString::from(format!("sm-opt-{key}-{idx}")))
                                    .px(px(8.))
                                    .py(px(6.))
                                    .rounded(px(6.))
                                    .text_size(px(12.))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(rgba(0xa598d81f)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cb(this, v.clone());
                                        if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                            m.open_dropdown = None;
                                        }
                                        cx.notify();
                                    }))
                                    .child(l)
                            })),
                    )
                })
        };

        let member_opts: Vec<(String, String)> = m
            .members
            .iter()
            .map(|id| (id.clone(), self.member_name(id)))
            .collect();
        let mut model_opts: Vec<(String, String)> = vec![(String::new(), "沿用本机默认".into())];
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
        let effort_opts: Vec<(String, String)> =
            std::iter::once((String::new(), "沿用默认强度".into()))
                .chain(
                    efforts
                        .into_iter()
                        .map(|e| (e.clone(), effort_label(&e).to_string())),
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
                    member_opts,
                    std::rc::Rc::new(|this, val| {
                        let cid = match this.dialogs.active.as_ref() {
                            Some(ActiveDialog::SessionModel(m)) => m.conversation_id.clone(),
                            _ => return,
                        };
                        if let Some(d) = this.detail.as_ref().filter(|d| d.conversation.id == cid) {
                            let s = d.sessions.iter().find(|s| s.agent_id == val).cloned().unwrap_or_default();
                            let base = crate::snapshot::base_agent(&val);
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
                    p_opts,
                    std::rc::Rc::new(|this, val| {
                        if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                            m.provider = val;
                            m.model.clear();
                            m.effort.clear();
                        }
                    }),
                ))
            })
            .child(dd_select(
                "model",
                "模型",
                model_label,
                model_opts,
                std::rc::Rc::new(|this, val| {
                    if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                        m.model = val;
                        m.effort.clear();
                    }
                }),
            ))
            .child(dd_select(
                "effort",
                "思考强度",
                effort_lbl,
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
                            .text_color(rgb(0x8a90a8))
                            .child(if connected {
                                "选项来自本机成员模型目录；从下一条消息开始使用。"
                            } else {
                                "连接成员后可读取模型目录；当前设置只保存到本机会话。"
                            }),
                    )
                    .when(!connected, |d| {
                        d.child(
                            panel_secondary_button("sm-connect-btn", btn, "连接并读取模型", false)
                                .on_click(cx.listener(move |_this, _, window, cx| {
                                    let task = invoke::<RuntimeSnapshot>(
                                        cx,
                                        format!("connect_{}", harness_key(&aid_conn)),
                                        json!({}),
                                    );
                                    let aid_c = aid_conn.clone();
                                    let cid_c = cid_reopen.clone();
                                    cx.spawn_in(window, async move |this, cx| {
                                        if let Ok(snap) = task.await {
                                            let _ = this.update_in(cx, |this, window, cx| {
                                                let base = crate::snapshot::base_agent(&aid_c).to_string();
                                                this.adopt_runtime(&base, snap, cx);
                                                this.open_session_model_modal(cid_c, Some(aid_c), window, cx);
                                            });
                                        }
                                    })
                                    .detach();
                                })),
                        )
                    }),
            )
            .when(!err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(err))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        panel_secondary_button("sm-reset-btn", btn, "恢复默认", busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(ActiveDialog::SessionModel(m)) = this.dialogs.active.as_mut() {
                                    m.model.clear();
                                    m.effort.clear();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        primary_button("sm-save-btn", btn, if busy { "保存中…" } else { "保存设置" }, busy || archived)
                            .h(px(34.))
                            .rounded(px(8.))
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
        discussion_busy, folder_basename, load_discussion_prefs, validate_and_build_create_args,
        NewConvKind,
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
        assert_eq!(NewConvKind::ProjectGroup.api_kind(), "group");
    }

    #[test]
    fn create_conversation_args_validation_and_assembly() {
        assert!(validate_and_build_create_args(
            NewConvKind::Direct,
            "  ",
            &["codex-win".into()],
            "",
            "",
            None,
        )
        .is_err());
        assert!(validate_and_build_create_args(
            NewConvKind::Direct,
            "私聊",
            &["codex-win".into(), "claude-win".into()],
            "",
            "",
            None,
        )
        .is_err());

        let direct = validate_and_build_create_args(
            NewConvKind::Direct,
            " 代码评审 ",
            &["codex-win".into()],
            "",
            "",
            None,
        )
        .unwrap();
        assert_eq!(direct["title"], "代码评审");
        assert_eq!(direct["kind"], "direct");
        assert_eq!(direct["members"][0], "codex-win");

        let group = validate_and_build_create_args(
            NewConvKind::Group,
            "架构讨论",
            &["hermes-win".into(), "codex-win".into()],
            "",
            "",
            None,
        )
        .unwrap();
        assert_eq!(group["kind"], "group");
        assert_eq!(group["members"].as_array().unwrap().len(), 2);

        assert!(validate_and_build_create_args(
            NewConvKind::ProjectGroup,
            "同席",
            &["claude-win".into()],
            "",
            r"D:\AI\tongxi",
            None,
        )
        .is_err());

        let proj = validate_and_build_create_args(
            NewConvKind::ProjectGroup,
            "同席",
            &["claude-win".into(), "codex-win".into()],
            "tongxi",
            r"D:\AI\tongxi",
            None,
        )
        .unwrap();
        assert_eq!(proj["kind"], "group");
        assert_eq!(proj["members"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn folder_basename_and_discussion_prefs_roundtrip() {
        assert_eq!(folder_basename(r"D:\AI\tongxi\"), "tongxi");
        assert_eq!(folder_basename("/home/user/repo"), "repo");

        let members = vec!["codex-win".into(), "claude-win".into(), "albion-wsl".into()];
        let defaults = load_discussion_prefs("nonexistent-test-id-1234", &members);
        assert_eq!(defaults.rounds, 1);
        assert_eq!(defaults.participants, vec!["codex-win", "claude-win"]);
    }
}
