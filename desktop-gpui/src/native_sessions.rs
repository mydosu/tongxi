//! 原生会话接入弹窗与嵌入式列表：src/project_sessions.ts + src/seats.ts + src/main.ts (showNativeSessions) 的 GPUI 迁移。
//! 支持在私聊或项目群（按席位切换）中搜索、筛选并一键接入成员本机原生会话，以及断线时一键连接读取。

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local};
use gpui_kit::{
    component::input::{Input, InputEvent, InputState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{json, Value};

use crate::{
    harness_key,
    snapshot::base_agent,
    transport::invoke,
    types::{BindingChoice, ConversationDetail, NativeSession, RuntimeSnapshot, SessionBinding},
    ui::{icon, primary_button, text_button, INK, LINE},
    Hub, Screen,
};

pub const PROJECT_AGENTS: [&str; 6] = [
    "codex-win",
    "hermes-win",
    "dsh-win",
    "claude-win",
    "opencode-win",
    "antigravity-win",
];

const COORDINATOR_PREF: [&str; 6] = [
    "claude-win",
    "codex-win",
    "hermes-win",
    "dsh-win",
    "opencode-win",
    "antigravity-win",
];

/// src/seats.ts: 判断是否为项目席位（含 `-brain` 或 `-2`..`-4`）。
pub fn is_seat(id: &str) -> bool {
    let base = base_agent(id);
    if base == id || !PROJECT_AGENTS.contains(&base) {
        return false;
    }
    let tail = id.strip_prefix(base).and_then(|s| s.strip_prefix('-')).unwrap_or("");
    tail == "brain" || matches!(tail, "2" | "3" | "4")
}

pub fn is_brain(id: &str) -> bool {
    let base = base_agent(id);
    PROJECT_AGENTS.contains(&base) && id.ends_with("-brain")
}

#[allow(dead_code)]
pub fn seat_slot(id: &str) -> &str {
    if is_brain(id) || !is_seat(id) {
        return "";
    }
    id.rsplit('-').next().unwrap_or("")
}

/// src/project_ui.ts: 去掉 Windows 规范化前缀 `\\?\`。
pub fn plain_path(path: &str) -> &str {
    path.strip_prefix(r"\\?\").unwrap_or(path)
}

/// src/project_sessions.ts: 默认主脑顺位。
pub fn default_coordinator(members: &[String], saved: Option<&str>) -> String {
    if let Some(s) = saved.filter(|s| members.iter().any(|m| m == *s)) {
        return s.to_string();
    }
    COORDINATOR_PREF
        .iter()
        .find(|p| members.iter().any(|m| m == *p))
        .map(|s| (*s).to_string())
        .or_else(|| members.first().cloned())
        .unwrap_or_default()
}

pub fn short_session_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() > 14 {
        let head: String = chars[..8].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}…{tail}")
    } else {
        id.to_string()
    }
}

pub fn format_session_when(value: Option<&str>) -> String {
    let Some(raw) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return "时间未知".into();
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        let local: DateTime<Local> = dt.with_timezone(&Local);
        return local.format("%m月%d日 %H:%M").to_string();
    }
    raw.to_string()
}

pub fn normalize_session_title(title: Option<&str>) -> String {
    let cleaned: String = title
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        "未命名会话".into()
    } else {
        cleaned
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NativeSessionFilter {
    #[default]
    All,
    Available,
    Current,
}

impl NativeSessionFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Available => "可接入",
            Self::Current => "当前绑定",
        }
    }
}

/// 按搜索词与状态筛选原生会话。
pub fn filter_native_sessions<'a>(
    sessions: &'a [NativeSession],
    query: &str,
    filter: NativeSessionFilter,
    current_override: Option<&str>,
) -> Vec<&'a NativeSession> {
    let q = query.trim().to_lowercase();
    sessions
        .iter()
        .filter(|s| {
            let is_current = current_override
                .map(|c| c == s.id)
                .unwrap_or(s.current);
            let is_taken = !is_current && s.occupied_by.as_deref().is_some_and(|o| !o.is_empty());
            let pass_filter = match filter {
                NativeSessionFilter::All => true,
                NativeSessionFilter::Available => !is_taken,
                NativeSessionFilter::Current => is_current,
            };
            if !pass_filter {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            s.title.as_deref().unwrap_or("").to_lowercase().contains(&q)
                || s.cwd.as_deref().unwrap_or("").to_lowercase().contains(&q)
                || s.id.to_lowercase().contains(&q)
        })
        .collect()
}

pub fn build_attach_native_session_args(
    conversation_id: &str,
    agent_id: &str,
    session: &NativeSession,
) -> Value {
    let cwd = session
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title = session
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    json!({
        "conversationId": conversation_id,
        "agentId": agent_id,
        "nativeSessionId": session.id,
        "nativeCwd": cwd,
        "title": title,
    })
}

pub struct NativeSessionsModal {
    pub conversation_id: String,
    pub detail: Option<ConversationDetail>,
    pub selected_seat: String,
    pub bindings: Vec<SessionBinding>,
    pub filter: NativeSessionFilter,
    pub search_input: Entity<InputState>,
    pub _search_sub: Subscription,
    pub attaching_id: Option<String>,
    pub error: String,
}

#[derive(Default)]
pub struct NativeSessionsState {
    /// 以 (base_agent, conversation_id_key) 缓存或按 base_agent 缓存（project_sessions.ts 按 base_agent 缓存）。
    pub lists: HashMap<String, Vec<NativeSession>>,
    pub loading: HashSet<String>,
    pub errors: HashMap<String, String>,
    pub modal: Option<NativeSessionsModal>,
    pub inline_conv: String,
    pub inline_search: Option<Entity<InputState>>,
    pub _inline_sub: Option<Subscription>,
    pub inline_filter: NativeSessionFilter,
    pub inline_attaching: Option<String>,
}

impl Hub {
    /// 暴露给页头/成员面板调用的公共方法：打开原生会话接入弹窗。
    pub fn open_native_sessions(
        &mut self,
        conv_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索会话标题、目录或 ID"));
        let sub = cx.subscribe_in(&search_input, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        let cached_detail = self
            .detail
            .as_ref()
            .filter(|d| d.conversation.id == conv_id)
            .cloned();
        let initial_seat = cached_detail
            .as_ref()
            .map(|d| {
                if d.project.is_some() {
                    d.project_agent_chats
                        .iter()
                        .find(|c| !is_brain(&c.agent_id))
                        .or_else(|| d.project_agent_chats.first())
                        .map(|c| c.agent_id.clone())
                        .unwrap_or_default()
                } else {
                    d.conversation.members.first().cloned().unwrap_or_default()
                }
            })
            .unwrap_or_default();

        self.native_sessions.modal = Some(NativeSessionsModal {
            conversation_id: conv_id.clone(),
            detail: cached_detail.clone(),
            selected_seat: initial_seat.clone(),
            bindings: Vec::new(),
            filter: NativeSessionFilter::All,
            search_input,
            _search_sub: sub,
            attaching_id: None,
            error: String::new(),
        });
        cx.notify();

        let detail_task = invoke::<ConversationDetail>(cx, "get_conversation", json!({ "id": conv_id }));
        let cid = conv_id.clone();
        cx.spawn(async move |this, cx| {
            let res = detail_task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(d) => {
                        let seat = if d.project.is_some() {
                            d.project_agent_chats
                                .iter()
                                .find(|c| !is_brain(&c.agent_id))
                                .or_else(|| d.project_agent_chats.first())
                                .map(|c| c.agent_id.clone())
                                .unwrap_or_default()
                        } else {
                            d.conversation.members.first().cloned().unwrap_or_default()
                        };
                        let is_proj = d.project.is_some();
                        let query_conv = if is_proj { None } else { Some(cid.clone()) };
                        if let Some(m) = this.native_sessions.modal.as_mut().filter(|m| m.conversation_id == cid) {
                            if m.selected_seat.is_empty() {
                                m.selected_seat = seat.clone();
                            }
                            m.detail = Some(d);
                        }
                        if is_proj {
                            this.load_project_bindings_for_modal(cid.clone(), cx);
                        }
                        let active_seat = this
                            .native_sessions
                            .modal
                            .as_ref()
                            .map(|m| m.selected_seat.clone())
                            .unwrap_or(seat);
                        if !active_seat.is_empty() {
                            this.load_native_sessions_for(active_seat, query_conv, true, cx);
                        }
                        cx.notify();
                    }
                    Err(e) => {
                        if let Some(m) = this.native_sessions.modal.as_mut().filter(|m| m.conversation_id == cid) {
                            m.error = e;
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn close_native_sessions(&mut self, cx: &mut Context<Self>) {
        self.native_sessions.modal = None;
        cx.notify();
    }

    fn load_project_bindings_for_modal(&mut self, conv_id: String, cx: &mut Context<Self>) {
        let task = invoke::<Vec<SessionBinding>>(
            cx,
            "project_session_bindings",
            json!({ "conversationId": conv_id }),
        );
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(m) = this.native_sessions.modal.as_mut().filter(|m| m.conversation_id == conv_id) {
                    match res {
                        Ok(bindings) => m.bindings = bindings,
                        Err(e) => m.error = e,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load_native_sessions_for(
        &mut self,
        agent_id: String,
        conversation_id: Option<String>,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let base = base_agent(&agent_id).to_string();
        if base.is_empty() {
            return;
        }
        if !force && self.native_sessions.lists.contains_key(&base) {
            return;
        }
        if self.native_sessions.loading.contains(&base) {
            return;
        }
        self.native_sessions.loading.insert(base.clone());
        self.native_sessions.errors.remove(&base);
        cx.notify();

        let task = invoke::<Vec<NativeSession>>(
            cx,
            "native_sessions",
            json!({ "agentId": base, "conversationId": conversation_id }),
        );
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.native_sessions.loading.remove(&base);
                match res {
                    Ok(list) => {
                        this.native_sessions.errors.remove(&base);
                        this.native_sessions.lists.insert(base, list);
                    }
                    Err(e) => {
                        this.native_sessions.errors.insert(base, e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn connect_and_reload_native_sessions(
        &mut self,
        agent_id: String,
        conversation_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let base = base_agent(&agent_id).to_string();
        self.native_sessions.loading.insert(base.clone());
        self.native_sessions.errors.remove(&base);
        cx.notify();
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{}", harness_key(&base)), json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.native_sessions.loading.remove(&base);
                match res {
                    Ok(snap) => {
                        this.adopt_runtime(&base, snap, cx);
                        this.load_native_sessions_for(base, conversation_id, true, cx);
                    }
                    Err(e) => {
                        this.native_sessions.errors.insert(base, e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn attach_native_session_cmd(
        &mut self,
        conv_id: String,
        agent_id: String,
        session: NativeSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sid = session.id.clone();
        if let Some(m) = self.native_sessions.modal.as_mut() {
            m.attaching_id = Some(sid.clone());
            m.error.clear();
        }
        self.native_sessions.inline_attaching = Some(sid);
        cx.notify();

        let args = build_attach_native_session_args(&conv_id, &agent_id, &session);
        let task = invoke::<ConversationDetail>(cx, "attach_native_session", args);
        let base = base_agent(&agent_id).to_string();
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(m) = this.native_sessions.modal.as_mut() {
                    m.attaching_id = None;
                }
                this.native_sessions.inline_attaching = None;
                match res {
                    Ok(saved) => {
                        let name = this.global_name(&base);
                        if this.detail.as_ref().is_some_and(|d| d.conversation.id == saved.conversation.id) {
                            this.detail = Some(saved.clone());
                        }
                        if let Some(m) = this.native_sessions.modal.as_mut().filter(|m| m.conversation_id == conv_id) {
                            m.detail = Some(saved);
                        }
                        this.load_native_sessions_for(base, Some(conv_id.clone()), true, cx);
                        this.refresh_list(false, window, cx);
                        this.toast(
                            format!("已接入，下一条给{name}的消息会续在这个原生会话里"),
                            false,
                            cx,
                        );
                    }
                    Err(e) => {
                        if let Some(m) = this.native_sessions.modal.as_mut() {
                            m.error = e.clone();
                        }
                        this.toast(e, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn bind_project_seat_native_session(
        &mut self,
        group_id: String,
        seat_id: String,
        native_id: Option<String>,
        native_cwd: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(m) = self.native_sessions.modal.as_mut() {
            m.attaching_id = Some(native_id.clone().unwrap_or_else(|| "__new__".into()));
            m.error.clear();
        }
        cx.notify();

        let choice = BindingChoice {
            agent_id: seat_id.clone(),
            target: "member".into(),
            native_session_id: native_id.clone(),
            native_cwd,
        };
        let task = invoke::<Vec<SessionBinding>>(
            cx,
            "bind_project_sessions",
            json!({
                "conversationId": group_id,
                "bindings": [choice],
            }),
        );
        let base = base_agent(&seat_id).to_string();
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(m) = this.native_sessions.modal.as_mut() {
                    m.attaching_id = None;
                }
                match res {
                    Ok(bindings) => {
                        if let Some(m) = this.native_sessions.modal.as_mut().filter(|m| m.conversation_id == group_id) {
                            m.bindings = bindings.clone();
                        }
                        this.sync_member_panel_bindings(group_id.clone(), bindings);
                        this.load_native_sessions_for(base, None, true, cx);
                        if this.selected.as_deref() == Some(&group_id) && this.screen == Screen::Chat {
                            this.select_conversation(group_id, window, cx);
                        }
                        let msg = if native_id.is_some() {
                            "已接入原生会话，下一轮生效"
                        } else {
                            "已切回新建原生会话"
                        };
                        this.toast(msg, false, cx);
                    }
                    Err(e) => {
                        if let Some(m) = this.native_sessions.modal.as_mut() {
                            m.error = e.clone();
                        }
                        this.toast(e, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_native_sessions_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.native_sessions.modal.as_ref()?;
        let conv_id = m.conversation_id.clone();
        let detail = m.detail.clone();
        let is_project = detail.as_ref().is_some_and(|d| d.project.is_some());
        let selected_seat = m.selected_seat.clone();
        let bindings = m.bindings.clone();
        let filter = m.filter;
        let search_input = m.search_input.clone();
        let query = search_input.read(cx).value().to_string();
        let attaching = m.attaching_id.clone();
        let modal_error = m.error.clone();
        let btn = self.btn;

        let seat_tabs: Vec<(String, String)> = if let Some(d) = &detail {
            if is_project {
                d.project_agent_chats
                    .iter()
                    .map(|c| {
                        let label = if c.name.is_empty() {
                            self.global_name(&c.agent_id)
                        } else {
                            c.name.clone()
                        };
                        (c.agent_id.clone(), label)
                    })
                    .collect()
            } else {
                d.conversation
                    .members
                    .iter()
                    .map(|id| (id.clone(), self.global_name(id)))
                    .collect()
            }
        } else {
            Vec::new()
        };

        let base = base_agent(&selected_seat).to_string();
        let is_loading = self.native_sessions.loading.contains(&base);
        let load_err = self.native_sessions.errors.get(&base).cloned();
        let raw_list = self.native_sessions.lists.get(&base).cloned().unwrap_or_default();

        let current_binding = if is_project {
            bindings.iter().find(|b| b.agent_id == selected_seat).cloned()
        } else {
            detail
                .as_ref()
                .and_then(|d| d.sessions.iter().find(|s| s.agent_id == selected_seat))
                .map(|s| SessionBinding {
                    agent_id: s.agent_id.clone(),
                    target: "member".into(),
                    native_session_id: s.native_session_id.clone(),
                    native_cwd: s.native_cwd.clone(),
                    busy: false,
                })
        };
        let current_native_id = current_binding
            .as_ref()
            .and_then(|b| b.native_session_id.clone());
        let seat_busy = current_binding.as_ref().is_some_and(|b| b.busy);

        let filtered: Vec<NativeSession> = filter_native_sessions(
            &raw_list,
            &query,
            filter,
            current_native_id.as_deref(),
        )
        .into_iter()
        .cloned()
        .collect();

        let query_conv = if is_project { None } else { Some(conv_id.clone()) };

        let body: AnyElement = if selected_seat.is_empty() {
            div()
                .py(px(16.))
                .text_size(px(12.5))
                .text_color(rgb(0x666d8c))
                .child("正在读取会话信息…")
                .into_any_element()
        } else if is_loading && raw_list.is_empty() {
            div()
                .py(px(16.))
                .text_size(px(12.5))
                .text_color(rgb(0x666d8c))
                .child("正在读取原生会话列表…")
                .into_any_element()
        } else if let Some(err) = load_err {
            let aid_conn = selected_seat.clone();
            let qc = query_conv.clone();
            div()
                .p(px(14.))
                .rounded(px(12.))
                .bg(rgba(0xffffff73))
                .border_1()
                .border_color(rgba(LINE))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(rgb(0x666d8c))
                        .child(format!("读取失败：{err}")),
                )
                .child(
                    primary_button("ns-connect-btn", btn, "连接后读取", false)
                        .h(px(32.))
                        .rounded(px(8.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_and_reload_native_sessions(aid_conn.clone(), qc.clone(), cx);
                        })),
                )
                .into_any_element()
        } else {
            let unbind_row = if is_project && current_native_id.is_some() {
                let gid = conv_id.clone();
                let sid = selected_seat.clone();
                Some(
                    div()
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgba(0xffffff73))
                        .border_1()
                        .border_color(rgba(LINE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child("＋ 新建原生会话（解除当前绑定）"))
                                .child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).child("下一条消息由该席位在项目目录下新建原生会话")),
                        )
                        .child(
                            text_button("ns-unbind-seat", "切换为新建")
                                .when(seat_busy || attaching.is_some(), |d| d.opacity(0.5))
                                .when(!seat_busy && attaching.is_none(), |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        this.bind_project_seat_native_session(gid.clone(), sid.clone(), None, None, window, cx);
                                    }))
                                }),
                        ),
                )
            } else {
                None
            };

            let rows: Vec<AnyElement> = if filtered.is_empty() {
                vec![div()
                    .py(px(20.))
                    .text_size(px(12.5))
                    .text_color(rgb(0x8a90a8))
                    .child(if raw_list.is_empty() {
                        "这个成员目前没有可列出的历史会话。它自己的会话记录在它那一边，本软件只读不改。"
                    } else {
                        "没有匹配的原生会话"
                    })
                    .into_any_element()]
            } else {
                filtered
                    .into_iter()
                    .enumerate()
                    .map(|(idx, s)| {
                        let is_current = current_native_id
                            .as_deref()
                            .map(|c| c == s.id)
                            .unwrap_or(s.current);
                        let occupied = if is_current {
                            None
                        } else {
                            s.occupied_by.clone().filter(|o| !o.is_empty())
                        };
                        let title = normalize_session_title(s.title.as_deref());
                        let when = format_session_when(s.updated_at.as_deref());
                        let cwd_line = s
                            .cwd
                            .as_deref()
                            .filter(|c| !c.is_empty())
                            .map(|c| format!("{when} · {}", plain_path(c)))
                            .unwrap_or(when);
                        let sid = s.id.clone();
                        let is_attaching = attaching.as_deref() == Some(sid.as_str());

                        let action: AnyElement = if is_current {
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(btn.opacity(0.14))
                                .text_size(px(11.5))
                                .text_color(btn)
                                .child("当前会话")
                                .into_any_element()
                        } else if let Some(occ) = occupied {
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(0x8a90a8))
                                .child(format!("已被「{occ}」占用"))
                                .into_any_element()
                        } else {
                            let s_clone = s.clone();
                            let cid = conv_id.clone();
                            let target_agent = selected_seat.clone();
                            div()
                                .id(("ns-attach", idx))
                                .h(px(30.))
                                .px(px(12.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff73))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(rgb(0x4b5373))
                                .when(seat_busy || attaching.is_some(), |d| d.opacity(0.5))
                                .when(!seat_busy && attaching.is_none(), |d| {
                                    d.cursor_pointer()
                                        .hover(|d| d.bg(btn.opacity(0.14)).text_color(btn).border_color(btn.opacity(0.3)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if is_project {
                                                this.bind_project_seat_native_session(
                                                    cid.clone(),
                                                    target_agent.clone(),
                                                    Some(s_clone.id.clone()),
                                                    s_clone.cwd.clone(),
                                                    window,
                                                    cx,
                                                );
                                            } else {
                                                this.attach_native_session_cmd(
                                                    cid.clone(),
                                                    target_agent.clone(),
                                                    s_clone.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        }))
                                })
                                .child(if is_attaching { "接入中…" } else { "接入" })
                                .into_any_element()
                        };

                        div()
                            .id(("ns-row", idx))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(10.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(if is_current { btn.opacity(0.4) } else { rgba(LINE).into() })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).truncate().child(title))
                                    .child(div().text_size(px(11.5)).text_color(rgb(0x8a90a8)).truncate().child(cwd_line))
                                    .child(div().text_size(px(10.5)).text_color(rgb(0xa2a9bc)).truncate().child(short_session_id(&sid))),
                            )
                            .child(action)
                            .into_any_element()
                    })
                    .collect()
            };

            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .when(seat_busy, |d| {
                    d.child(
                        div()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .bg(rgba(0xb5873a1a))
                            .text_size(px(12.))
                            .text_color(rgb(0x9a6d28))
                            .child("该席位正在执行任务，结束后才能切换绑定的原生会话。"),
                    )
                })
                .children(unbind_row)
                .child(
                    div()
                        .id("ns-modal-list")
                        .max_h(px(340.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(rows),
                )
                .into_any_element()
        };

        let seat_switcher = if seat_tabs.len() > 1 {
            let qc = query_conv.clone();
            Some(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(seat_tabs.into_iter().enumerate().map(|(i, (seat_id, label))| {
                        let on = seat_id == selected_seat;
                        let qc2 = qc.clone();
                        div()
                            .id(("ns-seat-tab", i))
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(8.))
                            .text_size(px(12.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(btn.opacity(0.14)).text_color(rgba(INK)).font_weight(FontWeight::MEDIUM))
                            .when(!on, |d| d.bg(rgba(0xffffff73)).text_color(rgb(0x5f6787)).hover(|d| d.bg(rgba(0xffffffb3))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(m) = this.native_sessions.modal.as_mut() {
                                    m.selected_seat = seat_id.clone();
                                    m.error.clear();
                                }
                                this.load_native_sessions_for(seat_id.clone(), qc2.clone(), false, cx);
                                cx.notify();
                            }))
                            .child(label)
                    })),
            )
        } else {
            None
        };

        let qc_refresh = query_conv;
        let refresh_seat = selected_seat.clone();

        Some(
            div()
                .id("native-sessions-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x403e6433))
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .on_click(cx.listener(|this, _, _, cx| this.close_native_sessions(cx)))
                .child(
                    div()
                        .id("native-sessions-card")
                        .w_full()
                        .max_w(px(620.))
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
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("接入原生会话"))
                                        .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("查看成员本机已有会话并接入当前对话；同席只读不改动原会话。")),
                                )
                                .child(
                                    div()
                                        .id("ns-modal-close")
                                        .size(px(30.))
                                        .rounded(px(8.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(16.))
                                        .text_color(rgb(0x666d8c))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xffffffcc)))
                                        .on_click(cx.listener(|this, _, _, cx| this.close_native_sessions(cx)))
                                        .child("×"),
                                ),
                        )
                        .children(seat_switcher)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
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
                                        .gap(px(6.))
                                        .child(icon("search", 14., rgb(0x828891)))
                                        .child(div().flex_1().min_w_0().child(Input::new(&search_input).appearance(false).text_size(px(12.5)))),
                                )
                                .children([NativeSessionFilter::All, NativeSessionFilter::Available, NativeSessionFilter::Current].into_iter().enumerate().map(|(i, f)| {
                                    let on = filter == f;
                                    div()
                                        .id(("ns-filter", i))
                                        .h(px(32.))
                                        .px(px(10.))
                                        .rounded(px(8.))
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .when(on, |d| d.bg(btn.opacity(0.14)).text_color(rgba(INK)))
                                        .when(!on, |d| d.text_color(rgb(0x666d8c)).hover(|d| d.bg(rgba(0xffffff8c))))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(m) = this.native_sessions.modal.as_mut() {
                                                m.filter = f;
                                            }
                                            cx.notify();
                                        }))
                                        .child(f.label())
                                }))
                                .child(
                                    text_button("ns-refresh", if is_loading { "读取中…" } else { "刷新" })
                                        .when(!is_loading && !refresh_seat.is_empty(), |d| {
                                            d.on_click(cx.listener(move |this, _, _, cx| {
                                                this.load_native_sessions_for(refresh_seat.clone(), qc_refresh.clone(), true, cx);
                                            }))
                                        }),
                                ),
                        )
                        .child(body)
                        .when(!modal_error.is_empty(), |d| {
                            d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(modal_error))
                        }),
                )
                .into_any_element(),
        )
    }

    /// 成员面板（私聊模式）内嵌的原生会话列表（复刻 main.ts showNativeSessions）。
    pub fn render_inline_native_sessions(
        &mut self,
        conv_id: &str,
        agent_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.native_sessions.inline_conv != conv_id || self.native_sessions.inline_search.is_none() {
            self.native_sessions.inline_conv = conv_id.to_string();
            let inp = cx.new(|cx| InputState::new(window, cx).placeholder("筛选原生会话…"));
            let sub = cx.subscribe_in(&inp, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.native_sessions.inline_search = Some(inp);
            self.native_sessions._inline_sub = Some(sub);
            self.load_native_sessions_for(agent_id.to_string(), Some(conv_id.to_string()), true, cx);
        }

        let base = base_agent(agent_id).to_string();
        let is_loading = self.native_sessions.loading.contains(&base);
        let err = self.native_sessions.errors.get(&base).cloned();
        let list = self.native_sessions.lists.get(&base).cloned().unwrap_or_default();
        let search_inp = self.native_sessions.inline_search.as_ref().unwrap().clone();
        let query = search_inp.read(cx).value().to_string();
        let attaching = self.native_sessions.inline_attaching.clone();
        let btn = self.btn;

        if is_loading && list.is_empty() {
            return div().text_size(px(12.)).text_color(rgb(0x8a90a8)).child("正在读取…").into_any_element();
        }
        if let Some(err) = err {
            let aid = agent_id.to_string();
            let cid = conv_id.to_string();
            return div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(rgb(0x8a90a8)).child(format!("读取失败：{err}")))
                .child(
                    text_button("inline-ns-connect", "连接后读取")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_and_reload_native_sessions(aid.clone(), Some(cid.clone()), cx);
                        })),
                )
                .into_any_element();
        }

        let filtered: Vec<NativeSession> = filter_native_sessions(&list, &query, self.native_sessions.inline_filter, None)
            .into_iter()
            .cloned()
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!list.is_empty(), |d| {
                d.child(
                    div()
                        .h(px(30.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .bg(rgba(0xffffff73))
                        .border_1()
                        .border_color(rgba(LINE))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("search", 12., rgb(0x828891)))
                        .child(div().flex_1().min_w_0().child(Input::new(&search_inp).appearance(false).text_size(px(12.)))),
                )
            })
            .child(if filtered.is_empty() {
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0x8a90a8))
                    .child(if list.is_empty() {
                        "这个成员目前没有可列出的历史会话。它自己的会话记录在它那一边，本软件只读不改。"
                    } else {
                        "没有匹配的原生会话"
                    })
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(filtered.into_iter().enumerate().map(|(idx, s)| {
                        let title = normalize_session_title(s.title.as_deref());
                        let when = format_session_when(s.updated_at.as_deref());
                        let sub = s
                            .cwd
                            .as_deref()
                            .filter(|c| !c.is_empty())
                            .map(|c| format!("{when} · {}", plain_path(c)))
                            .unwrap_or(when);
                        let is_attaching = attaching.as_deref() == Some(s.id.as_str());
                        let right: AnyElement = if s.current {
                            div().text_size(px(11.)).text_color(btn).child("当前会话").into_any_element()
                        } else if let Some(occ) = s.occupied_by.as_deref().filter(|o| !o.is_empty()) {
                            div().text_size(px(11.)).text_color(rgb(0x8a90a8)).child(format!("已被「{occ}」占用")).into_any_element()
                        } else {
                            let s_clone = s.clone();
                            let cid = conv_id.to_string();
                            let aid = agent_id.to_string();
                            div()
                                .id(("inline-ns-attach", idx))
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(8.))
                                .text_size(px(12.))
                                .text_color(rgb(0x5d6788))
                                .when(attaching.is_none(), |d| {
                                    d.cursor_pointer()
                                        .hover(|d| d.bg(btn.opacity(0.14)).text_color(btn))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.attach_native_session_cmd(cid.clone(), aid.clone(), s_clone.clone(), window, cx);
                                        }))
                                })
                                .child(if is_attaching { "接入中…" } else { "接入" })
                                .into_any_element()
                        };
                        div()
                            .id(("inline-ns-row", idx))
                            .p(px(8.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffff73))
                            .border_1()
                            .border_color(rgba(LINE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).truncate().child(title))
                                    .child(div().text_size(px(11.)).text_color(rgb(0x8a90a8)).truncate().child(sub)),
                            )
                            .child(right)
                            .into_any_element()
                    }))
                    .into_any_element()
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_attach_native_session_args, default_coordinator, filter_native_sessions, is_brain,
        is_seat, normalize_session_title, plain_path, seat_slot, short_session_id,
        NativeSessionFilter,
    };
    use crate::types::{NativeSession, SessionBinding};

    #[test]
    fn parse_native_session_list_and_bindings() {
        let raw = r#"[
            {"id":"sess-1","title":"重构侧栏\n逻辑","cwd":"C:\\repo\\tongxi","updated_at":"2026-12-14T08:30:00Z","occupied_by":null,"current":true},
            {"id":"sess-2","title":null,"cwd":null,"updated_at":null,"occupied_by":"另一个项目","current":false}
        ]"#;
        let list: Vec<NativeSession> = serde_json::from_str(raw).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].current);
        assert_eq!(normalize_session_title(list[0].title.as_deref()), "重构侧栏 逻辑");
        assert_eq!(normalize_session_title(list[1].title.as_deref()), "未命名会话");
        assert_eq!(list[1].occupied_by.as_deref(), Some("另一个项目"));

        let bindings_json = r#"[
            {"agent_id":"claude-win-brain","target":"member","native_session_id":"s-brain","native_cwd":"D:\\AI\\tongxi","busy":false},
            {"agent_id":"codex-win-2","target":"member","native_session_id":null,"native_cwd":null,"busy":true}
        ]"#;
        let bindings: Vec<SessionBinding> = serde_json::from_str(bindings_json).unwrap();
        assert_eq!(bindings[0].agent_id, "claude-win-brain");
        assert!(is_brain(&bindings[0].agent_id));
        assert!(is_seat(&bindings[1].agent_id));
        assert_eq!(seat_slot(&bindings[1].agent_id), "2");
        assert!(bindings[1].busy);
    }

    #[test]
    fn filter_and_attach_args_match_contract() {
        let sessions = vec![
            NativeSession {
                id: "abc1234567890123".into(),
                title: Some("Fix Sidebar".into()),
                cwd: Some(r"D:\AI\tongxi".into()),
                updated_at: None,
                occupied_by: None,
                current: false,
            },
            NativeSession {
                id: "def9876543210".into(),
                title: Some("Other Task".into()),
                cwd: Some(r"D:\Other".into()),
                updated_at: None,
                occupied_by: Some("BusyRoom".into()),
                current: false,
            },
            NativeSession {
                id: "cur-1".into(),
                title: Some("Current".into()),
                cwd: None,
                updated_at: None,
                occupied_by: None,
                current: true,
            },
        ];

        assert_eq!(filter_native_sessions(&sessions, "", NativeSessionFilter::All, None).len(), 3);
        assert_eq!(filter_native_sessions(&sessions, "", NativeSessionFilter::Available, None).len(), 2);
        assert_eq!(filter_native_sessions(&sessions, "", NativeSessionFilter::Current, None).len(), 1);
        assert_eq!(filter_native_sessions(&sessions, "tongxi", NativeSessionFilter::All, None).len(), 1);

        let args = build_attach_native_session_args("conv-1", "codex-win", &sessions[0]);
        assert_eq!(args["conversationId"], "conv-1");
        assert_eq!(args["agentId"], "codex-win");
        assert_eq!(args["nativeSessionId"], "abc1234567890123");
        assert_eq!(args["nativeCwd"], r"D:\AI\tongxi");
        assert_eq!(args["title"], "Fix Sidebar");

        // current_override 覆盖原本的 current 标记（项目席位场景）
        assert_eq!(
            filter_native_sessions(&sessions, "", NativeSessionFilter::Current, Some("abc1234567890123"))
                .into_iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["abc1234567890123"]
        );
    }

    #[test]
    fn seat_and_coordinator_helpers() {
        assert_eq!(short_session_id("1234567890123456"), "12345678…3456");
        assert_eq!(short_session_id("short-id"), "short-id");
        assert_eq!(plain_path(r"\\?\D:\AI\tongxi"), r"D:\AI\tongxi");
        let members = vec!["hermes-win".into(), "codex-win".into()];
        assert_eq!(default_coordinator(&members, None), "codex-win");
        assert_eq!(default_coordinator(&members, Some("hermes-win")), "hermes-win");
    }
}
