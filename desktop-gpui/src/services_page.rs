//! 成员与服务、通用设置、主题背景、远程访问、应用更新与诊断导出页：
//! src/main.ts (renderServices 及相关动作) + src/agent_setup.ts 的 GPUI 一比一迁移。

use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    path::PathBuf,
    rc::Rc,
};

use base64::Engine;
use chrono::TimeZone;
use gpui_kit::{
    component::input::{Input, InputEvent, InputState, SelectAll, Textarea, TextareaState},
    prelude::FluentBuilder as _,
    *,
};
use image::{imageops, DynamicImage};
use serde_json::json;

use crate::{
    harness_key,
    inquiries::ld,
    motion::{self, OverlayKind},
    prefs,
    snapshot::base_agent,
    transport::{self, invoke},
    types::{
        Agent, AgentEnv, AppUpdate, CompanionInput, CompanionView, HermesProfiles, OwnAvatars,
        RemoteGatewayStatus, RuntimeSnapshot, ServiceCheckResult, ServiceInfo, ServiceUpdateStatus,
    },
    ui::{self, header_button, icon, page_header, primary_button, ACCENT2, INK, LINE, MONO},
    Hub, Screen,
};

const AUTO_CONNECT_KEY: &str = "hub.autoConnect";
const AUTO_PICKS_KEY: &str = "hub.autoConnectPicks";
const ONBOARDED_KEY: &str = "hub.onboarded";
const AGENT_RENAME_MAX_CHARS: usize = 20;
const COMPANION_NAME_MAX_CHARS: usize = 20;
const COMPANION_SUBTITLE_MAX_CHARS: usize = 40;
const COMPANION_PERSONA_MAX_CHARS: usize = 8000;
const MANAGED_SERVICES: [&str; 2] = ["dsh-win", "codex-win"];
const AVATAR_COLORS: [&str; 10] = [
    "#8b80c4", "#6f9fd8", "#4fa8b8", "#5fae86", "#d8a04f",
    "#e0806f", "#d47ba6", "#9a8478", "#5d6788", "#3a4157",
];

fn fallback_docs_url(agent_id: &str) -> &'static str {
    match agent_id {
        "codex-win" => "https://github.com/openai/codex",
        "claude-win" => "https://docs.anthropic.com/en/docs/claude-code",
        "hermes-win" => "https://github.com/NousResearch/hermes-agent",
        "opencode-win" => "https://opencode.ai/docs",
        "antigravity-win" => "https://antigravity.google",
        _ => "",
    }
}

pub fn load_picks() -> HashMap<String, bool> {
    prefs::get(AUTO_PICKS_KEY)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 可选成员默认不自动连，只有显式连过才自动连；任何成员断开过不再自动连（agent_setup.ts:28，G-002）。
pub fn should_auto_connect_agent(
    id: &str,
    installed: bool,
    connected: bool,
    picks: &HashMap<String, bool>,
) -> bool {
    let default_on = !matches!(id, "opencode-win" | "antigravity-win");
    installed && !connected && picks.get(id).copied().unwrap_or(default_on)
}

pub fn validate_companion_fields(
    name: &str,
    subtitle: Option<&str>,
    endpoint: &str,
    persona: Option<&str>,
) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("请填写陪伴名字".into());
    }
    if n.chars().count() > COMPANION_NAME_MAX_CHARS {
        return Err(format!("陪伴名字最多 {COMPANION_NAME_MAX_CHARS} 个字"));
    }
    if subtitle.is_some_and(|s| s.chars().count() > COMPANION_SUBTITLE_MAX_CHARS) {
        return Err(format!("一句话介绍最多 {COMPANION_SUBTITLE_MAX_CHARS} 个字"));
    }
    if endpoint.trim().is_empty() {
        return Err("请填写接口地址".into());
    }
    if persona.is_some_and(|s| s.chars().count() > COMPANION_PERSONA_MAX_CHARS) {
        return Err(format!("人设最多 {COMPANION_PERSONA_MAX_CHARS} 个字"));
    }
    Ok(())
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct SavedCheck {
    pub badge: String,
    pub detail: String,
    pub tip: String,
}

pub struct CompanionDraft {
    pub configured: bool,
    pub avatar: Option<String>,
    pub key_source: String,
    pub has_secret: bool,
    pub guide_open: bool,
    pub testing: bool,
    pub saving: bool,
    pub test_ok: Option<bool>,
    pub test_message: String,
    pub test_models: Vec<String>,
    pub error: String,
    pub name_input: Entity<InputState>,
    pub subtitle_input: Entity<InputState>,
    pub endpoint_input: Entity<InputState>,
    pub secret_input: Entity<InputState>,
    pub key_env_input: Entity<InputState>,
    pub key_file_input: Entity<InputState>,
    pub key_name_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub persona_input: Entity<TextareaState>,
    pub key_dropdown_open: bool,
    pub subs: Vec<Subscription>,
}

pub struct AppUpdateModal {
    pub update: AppUpdate,
    pub busy: bool,
    pub error: String,
}

#[derive(Default)]
pub struct ServicesState {
    pub initialized: bool,
    pub scroll: ScrollHandle,
    pub envs: Vec<AgentEnv>,
    pub scanning: bool,
    pub scan_error: Option<String>,
    pub inventory: HashMap<String, ServiceInfo>,
    pub service_updates: HashMap<String, ServiceUpdateStatus>,
    pub service_checks: HashMap<String, SavedCheck>,
    pub service_pending: HashMap<String, String>,
    pub hermes_profiles: Option<HermesProfiles>,
    pub hermes_selected: String,
    pub hermes_dropdown_open: bool,
    pub open_menu_agent: Option<String>,
    pub open_avatar_target: Option<String>,
    pub renaming_agent: Option<String>,
    pub rename_input: Option<Entity<InputState>>,
    pub rename_sub: Option<Subscription>,
    pub workspace_input: Option<Entity<InputState>>,
    pub workspace_sub: Option<Subscription>,
    pub workspace_loaded: bool,
    pub connecting_all: bool,
    pub updating_all: bool,
    pub exporting_diag: bool,
    pub checking_app_update: bool,
    pub remote_gateway: Option<RemoteGatewayStatus>,
    pub remote_gateway_desktop_only: bool,
    pub remote_gateway_missing: bool,
    pub remote_busy: bool,
    pub remote_poll: Option<Task<()>>,
    pub remote_port_input: Option<Entity<InputState>>,
    pub remote_port_sub: Option<Subscription>,
    pub remote_port_loaded: bool,
    pub remote_reset_armed: bool,
    pub install_confirm_agent: Option<String>,
    pub install_busy: bool,
    pub companion_modal: Option<CompanionDraft>,
    pub app_update: Option<AppUpdate>,
    pub app_update_modal: Option<AppUpdateModal>,
    pub busy_checks: HashSet<String>,
    pub busy_restarts: HashSet<String>,
    pub busy_models: HashSet<String>,
    pub picking_workspace: bool,
    pub modal_guard: ui::ModalBackdropGuard,
}

/// 判断是否为 `transport.rs` `DESKTOP_ONLY` 返回的桌面专属未接通错误。
pub fn is_desktop_only_error(err: &str) -> bool {
    err.contains("桌面专属") || err.contains("新桌面版还没做")
}

pub fn should_auto_connect_boot(
    info_autoconnect: Option<bool>,
    env_autoconnect: Option<&str>,
    pref_autoconnect: Option<&str>,
) -> bool {
    info_autoconnect != Some(false)
        && env_autoconnect != Some("0")
        && pref_autoconnect != Some("0")
}

/// UI 勾选框「启动时自动接入」只反映用户偏好（agent_setup.ts `autoConnectEnabled`，R2-5）；
/// 测试实例通过 `AGENT_HUB_AUTOCONNECT=0` 阻断开机自动连接由 `should_auto_connect_boot` 在 `auto_connect_on_boot_impl` 负责。
pub(crate) fn auto_connect_pref_enabled(pref_autoconnect: Option<&str>) -> bool {
    pref_autoconnect != Some("0")
}

pub fn auto_connect_enabled() -> bool {
    let pref_val = prefs::get(AUTO_CONNECT_KEY);
    auto_connect_pref_enabled(pref_val.as_deref())
}

pub fn set_auto_connect(on: bool) {
    prefs::set(AUTO_CONNECT_KEY, if on { "1" } else { "0" });
}

pub fn remember_pick(agent_id: &str, on: bool) {
    let mut picks: HashMap<String, bool> = prefs::get(AUTO_PICKS_KEY)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    picks.insert(agent_id.to_string(), on);
    if let Ok(json) = serde_json::to_string(&picks) {
        prefs::set(AUTO_PICKS_KEY, &json);
    }
}

pub fn service_version_text(info: Option<&ServiceInfo>, snapshot: Option<&RuntimeSnapshot>) -> String {
    let version = info
        .and_then(|i| i.runtime_version.as_deref())
        .or_else(|| snapshot.and_then(|s| s.version.as_deref()));
    let Some(v) = version.filter(|s| !s.is_empty()) else {
        return "版本未检测".into();
    };
    let source = info.map(|i| i.version_source.as_str()).unwrap_or("handshake");
    format!("运行 v{} · 来源 {source}", v.trim_start_matches(['v', 'V']))
}

pub fn update_state_label(state: &str) -> &str {
    match state {
        "unchecked" => "未检测",
        "managed" => "同席管理的版本",
        "external" => "本机安装的版本",
        "maintenance" => "维护中",
        "" => "未检测",
        other => other,
    }
}

pub fn format_check_result(agent_id: &str, result: &ServiceCheckResult) -> SavedCheck {
    let stamp = result.checked_at.parse::<i64>().ok();
    let checked_at = stamp
        .and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single())
        .map(|t| t.format("%m/%d %H:%M").to_string())
        .unwrap_or_else(|| result.checked_at.clone());
    let runtime = result
        .runtime_version
        .as_deref()
        .map(|v| format!("运行 v{v}"))
        .unwrap_or_else(|| "运行版本未检测".into());
    let installed = result
        .installed_version
        .as_deref()
        .map(|v| format!("安装 v{v}"))
        .unwrap_or_else(|| "安装版本未检测".into());
    let latest = result
        .latest_version
        .as_deref()
        .map(|v| format!("发行 v{v}"))
        .unwrap_or_else(|| "发行版本未知".into());
    let claude = agent_id == "claude-win";
    let verdict = if claude {
        match result.update_available {
            Some(true) => "已自动更新，重启会话以应用",
            Some(false) => "运行的就是已安装的版本",
            None => "未连接，无法比较版本",
        }
    } else {
        match result.update_available {
            Some(true) => "发现新版本",
            Some(false) => "已与发行版本核对，无更新",
            None => "未完成远程版本比较",
        }
    };
    let plan_line = match agent_id {
        "dsh-win" | "codex-win" => "可准备隔离候选后再更新；当前检查没有更改安装",
        "hermes-win" => "更新会交接给 Hermes 自己的更新通道：它会退出并重启",
        "claude-win" => "Claude Code 会自己自动更新；检测到已更新时点「重启」，重连后用上新版本和新的模型目录",
        "opencode-win" => "OpenCode 用它自己的 opencode upgrade 更新，更新后点「重启」",
        "antigravity-win" => "Antigravity 用它自己的 agy update 更新，更新后点「重启」",
        _ if result.update_available.is_none() => "仅本地版本检测，同席不代更新",
        _ => "由外部安装维护，同席不代你更新",
    };
    let detail = format!("{verdict} · {checked_at}");
    let tip = format!(
        "{} · {runtime} · {installed} · {latest} · 来源 {} · 检查来源 {} · {verdict} · {plan_line}",
        result.note, result.version_source, result.check_source
    );
    let badge = if claude {
        match result.update_available {
            Some(true) => format!(
                "已自动更新到 v{}，重启会话以应用",
                result.installed_version.as_deref().unwrap_or("")
            ),
            Some(false) => "无待应用的更新".into(),
            None => "未检测".into(),
        }
    } else {
        match result.update_available {
            Some(true) => result
                .latest_version
                .as_deref()
                .map(|v| format!("发现新版本 v{v}"))
                .unwrap_or_else(|| "发现新版本".into()),
            Some(false) => "已是最新".into(),
            None => "未检测".into(),
        }
    };
    SavedCheck { badge, detail, tip }
}

/// 头像缩放到 256×256 并编码为 data URL（agent_setup.ts shrink）。
fn shrink_avatar_file(path: &PathBuf) -> Result<String, String> {
    let img = image::open(path).map_err(|_| "无法读取所选头像图片，请换成 JPG / PNG / WebP".to_string())?;
    let rgba = img.to_rgba8();
    let side = rgba.width().min(rgba.height()).max(1);
    let x = ((rgba.width() - side) / 2) as u32;
    let y = (((rgba.height() - side) as f32 * 0.3).round() as u32).min(rgba.height().saturating_sub(side));
    let cropped = imageops::crop_imm(&rgba, x, y, side, side).to_image();
    let resized = imageops::resize(&cropped, 256, 256, imageops::FilterType::CatmullRom);
    let dyn_img = DynamicImage::ImageRgba8(resized);

    let mut buf = Vec::new();
    if dyn_img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::WebP).is_ok() {
        let encoded = format!("data:image/webp;base64,{}", base64::engine::general_purpose::STANDARD.encode(&buf));
        if encoded.len() <= 350_000 {
            return Ok(encoded);
        }
    }
    buf.clear();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85);
    enc.encode_image(&dyn_img.to_rgb8()).map_err(|e| format!("头像编码失败：{e}"))?;
    let encoded = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&buf));
    if encoded.len() > 350_000 {
        return Err("头像图片过大，请换一张小一点的图片".into());
    }
    Ok(encoded)
}

fn parse_color_hex(hex: &str) -> u32 {
    u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x8b80c4) << 8 | 0xff
}

fn key_source_label(source: &str) -> &'static str {
    match source {
        "inline" => "直接填写（加密保存在本机）",
        "env" => "从环境变量读取",
        "file" => "从 .env 文件读取",
        _ => "不需要",
    }
}

/// `.services-content .secondary`（theme.css 1085-1086）：常态透明无边无影、悬停淡白。
fn flat_btn(id: impl Into<ElementId>, label: impl Into<SharedString>, disabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .text_color(rgb(0x5d6788))
        .when(disabled, |d| d.opacity(0.55))
        .when(!disabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffff8c)).text_color(rgb(0x4b5373))))
        .child(label.into())
}

fn chip_btn(id: impl Into<ElementId>, label: impl Into<SharedString>, disabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(rgba(0xffffff8c))
        .border_1()
        .border_color(rgba(0xffffffd9))
        .shadow(vec![BoxShadow {
            color: rgba(0x5a609612).into(),
            offset: point(px(0.), px(1.)),
            blur_radius: crate::ui::css_blur(3.),
            spread_radius: px(0.),
            inset: false,
        }])
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .text_color(rgb(0x5d6788))
        .when(disabled, |d| d.opacity(0.55))
        .when(!disabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xffffffe6))))
        .child(label.into())
}

impl Hub {
    fn ensure_services_loaded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.services.workspace_input.is_none() {
            let inp = cx.new(|cx| InputState::new(window, cx).placeholder(r"例如 D:\Work"));
            let sub = cx.subscribe_in(&inp, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.save_default_workspace(cx);
                }
            });
            self.services.workspace_input = Some(inp);
            self.services.workspace_sub = Some(sub);
        }
        if self.services.remote_port_input.is_none() {
            let inp = cx.new(|cx| InputState::new(window, cx).placeholder("自动"));
            let sub = cx.subscribe_in(&inp, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.save_remote_port(window, cx);
                }
            });
            self.services.remote_port_input = Some(inp);
            self.services.remote_port_sub = Some(sub);
        }
        if !self.services.initialized {
            self.services.initialized = true;
            self.refresh_services_data(window, cx);
        } else if self.services.envs.is_empty() && !self.services.scanning && self.services.scan_error.is_none() {
            self.scan_agents_cmd(false, cx);
        }
    }

    pub fn refresh_services_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scan_agents_cmd(false, cx);
        self.refresh_service_inventory(cx);
        self.refresh_managed_update_statuses(cx);
        self.load_default_workspace(window, cx);
        self.load_hermes_profiles(cx);
        self.load_remote_gateway_status(window, cx);
    }

    /// G-002：桌面启动完成后的后台扫描、按 `hub.autoConnectPicks` 静默接入及 `hub.onboarded` 首次引导实现。
    #[allow(dead_code)]
    pub(crate) fn auto_connect_on_boot_impl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env_val = std::env::var("AGENT_HUB_AUTOCONNECT").ok();
        let pref_val = prefs::get(AUTO_CONNECT_KEY);
        let do_auto = should_auto_connect_boot(
            self.info.autoconnect,
            env_val.as_deref(),
            pref_val.as_deref(),
        );
        if !do_auto {
            // 环境变量/core 禁用自动接入（如测试实例设了 AGENT_HUB_AUTOCONNECT=0）时，绝不静默连真实成员。
            return;
        }
        let scan_t = Some(invoke::<Vec<AgentEnv>>(cx, "scan_agents", json!({})));
        let comp_t = Some(invoke::<CompanionView>(cx, "companion_config", json!({})));

        cx.spawn_in(window, async move |this, cx| {
            if let Some(scan_task) = scan_t {
                if let Ok(found) = scan_task.await {
                    let _ = this.update(cx, |this, cx| {
                        this.services.envs = found.clone();
                        this.services.scan_error = None;
                        cx.notify();
                    });
                    let picks = load_picks();
                    for env in found {
                        let Ok(should) = this.update(cx, |this, _| {
                            let connected = this
                                .runtimes
                                .get(base_agent(&env.id))
                                .is_some_and(|r| r.connection == "connected");
                            should_auto_connect_agent(&env.id, env.installed, connected, &picks)
                        }) else {
                            break;
                        };
                        if !should {
                            continue;
                        }
                        let key = harness_key(base_agent(&env.id));
                        let Ok(task) = this.update(cx, |_, cx| {
                            invoke::<RuntimeSnapshot>(cx, format!("connect_{key}"), json!({}))
                        }) else {
                            break;
                        };
                        if let Ok(snap) = task.await {
                            let id = env.id.clone();
                            let _ = this.update(cx, |this, cx| this.adopt_runtime(&id, snap, cx));
                        }
                    }
                }
            }

            if let Some(comp_task) = comp_t {
                if let Ok(cfg) = comp_task.await {
                    if cfg.configured {
                        let need = this
                            .update(cx, |this, _| {
                                this.runtimes
                                    .get("albion-wsl")
                                    .is_none_or(|r| r.connection != "connected")
                            })
                            .unwrap_or(false);
                        if need {
                            if let Ok(task) = this.update(cx, |_, cx| {
                                invoke::<RuntimeSnapshot>(cx, "connect_albion", json!({}))
                            }) {
                                if let Ok(snap) = task.await {
                                    let _ = this.update(cx, |this, cx| {
                                        this.adopt_runtime("albion-wsl", snap, cx)
                                    });
                                }
                            }
                        }
                    }
                }
            }

            let _ = this.update_in(cx, |this, window, cx| {
                this.refresh_service_inventory(cx);
                if prefs::get(ONBOARDED_KEY).is_none() {
                    prefs::set(ONBOARDED_KEY, "1");
                    let any_connected = this
                        .runtimes
                        .values()
                        .any(|r| r.connection == "connected");
                    if !any_connected && this.conversations.is_empty() {
                        this.enter_services(window, cx);
                        this.toast("欢迎来到同席，先扫描并接入你本机的成员吧", false, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn scan_agents_cmd(&mut self, show_toast: bool, cx: &mut Context<Self>) {
        if self.services.scanning {
            if show_toast {
                self.toast("正在扫描本机，请稍候…", false, cx);
            }
            return;
        }
        self.services.scanning = true;
        self.services.scan_error = None;
        cx.notify();
        let task = invoke::<Vec<AgentEnv>>(cx, "scan_agents", json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.scanning = false;
                match res {
                    Ok(envs) => {
                        this.services.envs = envs;
                        this.services.scan_error = None;
                        if show_toast {
                            this.toast("已重新扫描本机", false, cx);
                        }
                    }
                    Err(err) => {
                        this.services.scan_error = Some(err.clone());
                        this.toast(err, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_service_inventory(&mut self, cx: &mut Context<Self>) {
        let task = invoke::<Vec<ServiceInfo>>(cx, "service_inventory", json!({}));
        cx.spawn(async move |this, cx| {
            if let Ok(items) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.services.inventory.clear();
                    for item in items {
                        this.services.inventory.insert(item.id.clone(), item);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn refresh_managed_update_statuses(&mut self, cx: &mut Context<Self>) {
        for id in MANAGED_SERVICES {
            let task = invoke::<ServiceUpdateStatus>(cx, "service_update_status", json!({ "serviceId": id }));
            cx.spawn(async move |this, cx| {
                if let Ok(status) = task.await {
                    let _ = this.update(cx, |this, cx| {
                        this.services.service_updates.insert(id.to_string(), status);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    fn load_default_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.services.workspace_loaded {
            return;
        }
        let task = invoke::<Option<String>>(cx, "default_workspace", json!({}));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(root) = task.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.services.workspace_loaded = true;
                    if let Some(inp) = this.services.workspace_input.clone() {
                        inp.update(cx, |s, cx| s.set_value(root.unwrap_or_default(), window, cx));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_hermes_profiles(&mut self, cx: &mut Context<Self>) {
        let task = invoke::<HermesProfiles>(cx, "hermes_profiles", json!({}));
        cx.spawn(async move |this, cx| {
            if let Ok(p) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.services.hermes_selected = p.current.clone().unwrap_or_default();
                    this.services.hermes_profiles = Some(p);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_remote_gateway_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = invoke::<RemoteGatewayStatus>(cx, "remote_gateway_status", json!({}));
        self.services.remote_poll = Some(cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(status) => {
                        if !this.services.remote_port_loaded {
                            this.services.remote_port_loaded = true;
                            if let Some(inp) = this.services.remote_port_input.clone() {
                                let port = status.port.map(|p| p.to_string()).unwrap_or_default();
                                inp.update(cx, |s, cx| s.set_value(port, window, cx));
                            }
                        }
                        this.services.remote_gateway_missing = false;
                        this.apply_remote_status(status, window, cx);
                    }
                    Err(err) if is_desktop_only_error(&err) => {
                        this.services.remote_gateway = None;
                        this.services.remote_gateway_desktop_only = true;
                    }
                    Err(_) => {
                        this.services.remote_gateway = None;
                        this.services.remote_gateway_missing = true;
                    }
                }
                cx.notify();
            });
        }));
    }

    /// 开着却没跑起来时后端每 5 秒自己重试，这里跟着重读，连上了状态行自己变。
    fn apply_remote_status(&mut self, status: RemoteGatewayStatus, window: &mut Window, cx: &mut Context<Self>) {
        let waiting = status.enabled && !status.running;
        self.services.remote_gateway = Some(status);
        self.services.remote_gateway_desktop_only = false;
        self.services.remote_poll = waiting.then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                let _ = this.update_in(cx, |this, window, cx| this.load_remote_gateway_status(window, cx));
            })
        });
    }

    fn save_remote_port(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inp) = self.services.remote_port_input.clone() else { return };
        if self.services.remote_busy {
            return;
        }
        let text = inp.read(cx).value().trim().to_string();
        let port = match text.parse::<u16>() {
            Ok(port) if port > 0 => Some(port),
            _ if text.is_empty() => None,
            _ => return self.toast("端口要填 1–65535 的数字，留空是自动", true, cx),
        };
        self.services.remote_busy = true;
        cx.notify();
        let before = self.services.remote_gateway.as_ref().and_then(|s| s.address.clone());
        let task = invoke::<RemoteGatewayStatus>(cx, "set_remote_gateway_port", json!({ "port": port }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.services.remote_busy = false;
                match res {
                    Ok(status) => {
                        if status.error.is_some() {
                            this.toast("端口已保存，但没绑上，原因见状态行", true, cx);
                        } else if status.running && status.address != before {
                            this.toast("端口已换，请把新地址发到手机", false, cx);
                        } else {
                            this.toast("端口已保存", false, cx);
                        }
                        this.apply_remote_status(status, window, cx);
                    }
                    Err(err) => this.toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_agents_and_leader(&mut self, cx: &mut Context<Self>) {
        let agents_t = invoke::<Vec<Agent>>(cx, "list_agents", json!({}));
        let leader_t = invoke::<String>(cx, "leader_name", json!({}));
        cx.spawn(async move |this, cx| {
            let (a, l) = (agents_t.await, leader_t.await);
            let _ = this.update(cx, |this, cx| {
                if let Ok(agents) = a {
                    this.agents = agents;
                    this.faces
                        .retain(|k, _| k == "user" || k == "own" || k.starts_with("conversation:"));
                }
                if let Ok(leader) = l {
                    this.leader = leader;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_or_disconnect_service(&mut self, agent_id: String, connect: bool, cx: &mut Context<Self>) {
        let base = base_agent(&agent_id).to_string();
        if !connect {
            let key = harness_key(&base);
            let task = invoke::<RuntimeSnapshot>(cx, format!("disconnect_{key}"), json!({}));
            cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |this, cx| match res {
                    Ok(snap) => {
                        let name = this.global_name(&base);
                        this.adopt_runtime(&base, snap, cx);
                        remember_pick(&base, false);
                        this.refresh_service_inventory(cx);
                        this.toast(format!("{name} 已断开"), false, cx);
                    }
                    Err(err) => {
                        this.toast(err, true, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        if let Some(snap) = self.runtimes.get_mut(&base) {
            snap.connection = "connecting".into();
            cx.notify();
        }
        remember_pick(&base, true);
        let key = harness_key(&base);
        let task = invoke::<RuntimeSnapshot>(cx, format!("connect_{key}"), json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(snap) => {
                    let name = this.global_name(&base);
                    this.adopt_runtime(&base, snap, cx);
                    this.refresh_service_inventory(cx);
                    this.toast(format!("{name} 原生接口已连接"), false, cx);
                }
                Err(err) => {
                    if let Some(snap) = this.runtimes.get_mut(&base) {
                        if snap.connection == "connecting" {
                            snap.connection = "disconnected".into();
                        }
                    }
                    this.toast(err, true, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn check_service_update_cmd(&mut self, agent_id: String, cx: &mut Context<Self>) {
        if self.services.busy_checks.contains(&agent_id) {
            return;
        }
        self.services.busy_checks.insert(agent_id.clone());
        cx.notify();
        let task = invoke::<ServiceCheckResult>(cx, "check_service_update", json!({ "serviceId": agent_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.busy_checks.remove(&agent_id);
                match res {
                    Ok(result) => {
                        let saved = format_check_result(&agent_id, &result);
                        this.services.service_checks.insert(agent_id, saved);
                        cx.notify();
                    }
                    Err(err) => this.toast(err, true, cx),
                }
            });
        })
        .detach();
    }

    fn restart_service_cmd(&mut self, agent_id: String, cx: &mut Context<Self>) {
        if self.services.busy_restarts.contains(&agent_id) {
            return;
        }
        self.services.busy_restarts.insert(agent_id.clone());
        cx.notify();
        let task = invoke::<RuntimeSnapshot>(cx, "restart_service", json!({ "serviceId": agent_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.busy_restarts.remove(&agent_id);
                match res {
                    Ok(snap) => {
                        let name = this.global_name(&agent_id);
                        this.adopt_runtime(&agent_id, snap, cx);
                        this.refresh_service_inventory(cx);
                        this.toast(format!("{name} 已重启"), false, cx);
                    }
                    Err(err) => this.toast(err, true, cx),
                }
            });
        })
        .detach();
    }

    fn refresh_models_cmd(&mut self, agent_id: String, cx: &mut Context<Self>) {
        if self.services.busy_models.contains(&agent_id) {
            return;
        }
        let before: HashSet<String> = self
            .runtimes
            .get(base_agent(&agent_id))
            .map(|r| r.models.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default();
        self.services.busy_models.insert(agent_id.clone());
        cx.notify();
        let task = invoke::<RuntimeSnapshot>(cx, "refresh_models", json!({ "serviceId": agent_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.busy_models.remove(&agent_id);
                match res {
                    Ok(snap) => {
                        let added: Vec<String> = snap
                            .models
                            .iter()
                            .filter(|m| !before.contains(&m.id))
                            .map(|m| if m.name.is_empty() { m.id.clone() } else { m.name.clone() })
                            .collect();
                        let count = snap.models.len();
                        let name = this.global_name(&agent_id);
                        this.adopt_runtime(&agent_id, snap, cx);
                        let extra = if added.is_empty() {
                            "，没有新增".into()
                        } else {
                            format!("，新增 {}", added.join("、"))
                        };
                        this.toast(format!("{name} 的模型已刷新：共 {count} 个{extra}"), false, cx);
                    }
                    Err(err) => this.toast(err, true, cx),
                }
            });
        })
        .detach();
    }

    fn update_service_cmd(&mut self, agent_id: String, cx: &mut Context<Self>) {
        if self.services.service_pending.contains_key(&agent_id) {
            return;
        }
        self.services.service_pending.insert(agent_id.clone(), "update".into());
        cx.notify();
        let task = invoke::<RuntimeSnapshot>(cx, "update_service", json!({ "serviceId": agent_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.service_pending.remove(&agent_id);
                match res {
                    Ok(snap) => {
                        let version = snap.version.clone().map(|v| format!("到 v{}", v.trim_start_matches(['v', 'V']))).unwrap_or_default();
                        let name = this.global_name(&agent_id);
                        this.adopt_runtime(&agent_id, snap, cx);
                        this.services.service_checks.remove(&agent_id);
                        this.scan_agents_cmd(false, cx);
                        this.refresh_service_inventory(cx);
                        if MANAGED_SERVICES.contains(&agent_id.as_str()) {
                            this.refresh_managed_update_statuses(cx);
                        }
                        this.toast(format!("{name} 已更新{version}并接入"), false, cx);
                    }
                    Err(err) => {
                        let msg = if is_desktop_only_error(&err) {
                            "该更新操作仅在桌面本地模式可用".into()
                        } else {
                            format!("{}：{err}", this.global_name(&agent_id))
                        };
                        this.toast(msg, true, cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn rollback_service_cmd(&mut self, agent_id: String, cx: &mut Context<Self>) {
        if !self.services.service_updates.get(&agent_id).is_some_and(|s| s.rollback_available) {
            return self.toast("当前没有可回退的版本", true, cx);
        }
        if self.services.service_pending.contains_key(&agent_id) {
            return;
        }
        self.services.service_pending.insert(agent_id.clone(), "rollback".into());
        cx.notify();
        let task = invoke::<RuntimeSnapshot>(cx, "rollback_service_update", json!({ "serviceId": agent_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.service_pending.remove(&agent_id);
                match res {
                    Ok(snap) => {
                        let name = this.global_name(&agent_id);
                        this.adopt_runtime(&agent_id, snap, cx);
                        this.services.service_checks.remove(&agent_id);
                        this.scan_agents_cmd(false, cx);
                        this.refresh_service_inventory(cx);
                        this.refresh_managed_update_statuses(cx);
                        this.toast(format!("{name} 已回退到上一版本"), false, cx);
                    }
                    Err(err) => {
                        this.toast(err, true, cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn setup_agent_cmd(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let task = invoke::<String>(cx, "setup_agent", json!({ "agentId": agent_id }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(msg) => this.toast(msg, false, cx),
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn save_avatar_value(&mut self, target: String, value: Option<String>, done: &'static str, cx: &mut Context<Self>) {
        self.services.open_avatar_target = None;
        let is_agent = target.starts_with("agent:");
        let task = if let Some(agent_id) = target.strip_prefix("agent:") {
            invoke::<()>(cx, "set_agent_avatar", json!({ "agentId": agent_id, "avatar": value }))
        } else {
            let conv = target.strip_prefix("conversation:").map(str::to_string);
            invoke::<()>(cx, "set_own_avatar", json!({ "conversationId": conv, "avatar": value }))
        };
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    if is_agent {
                        this.reload_agents_and_leader(cx);
                    } else {
                        let own_t = invoke::<OwnAvatars>(cx, "own_avatars", json!({}));
                        cx.spawn(async move |this, cx| {
                            if let Ok(own) = own_t.await {
                                let _ = this.update(cx, |this, cx| {
                                    this.own = own;
                                    this.faces.remove("user");
                                    this.faces.remove("own");
                                    if let Some(cid) = target.strip_prefix("conversation:") {
                                        this.faces.remove(cid);
                                    }
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }
                    this.toast(done, false, cx);
                }
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn upload_avatar_file(&mut self, target: String, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择头像图片".into()),
        });
        cx.spawn(async move |this, cx| {
            let Some(path) = rx.await.ok().and_then(|r| r.ok()).flatten().and_then(|v| v.into_iter().next()) else {
                return;
            };
            let shrunk = cx.background_executor().spawn(async move { shrink_avatar_file(&path) }).await;
            let _ = this.update(cx, |this, cx| match shrunk {
                Ok(data_url) => this.save_avatar_value(target, Some(data_url), "头像已更换", cx),
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn start_rename_agent(&mut self, agent_id: String, current_name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let s = InputState::new(window, cx)
                .placeholder("成员名")
                .default_value(current_name);
            s.focus(window, cx);
            s
        });
        window.on_next_frame(|window, cx| {
            window.dispatch_action(Box::new(SelectAll), cx);
        });
        let aid = agent_id.clone();
        let inp_for_limit = input.clone();
        let sub = cx.subscribe_in(&input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let v = inp_for_limit.read(cx).value().to_string();
                if v.chars().count() > AGENT_RENAME_MAX_CHARS {
                    let capped: String = v.chars().take(AGENT_RENAME_MAX_CHARS).collect();
                    inp_for_limit.update(cx, |s, cx| s.set_value(capped, window, cx));
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_rename_agent(aid.clone(), cx),
            _ => {}
        });
        self.services.renaming_agent = Some(agent_id);
        self.services.rename_input = Some(input);
        self.services.rename_sub = Some(sub);
        cx.notify();
    }

    fn commit_rename_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let Some(input) = self.services.rename_input.clone() else { return };
        let name: String = input
            .read(cx)
            .value()
            .trim()
            .chars()
            .take(AGENT_RENAME_MAX_CHARS)
            .collect();
        self.services.renaming_agent = None;
        self.services.rename_input = None;
        self.services.rename_sub = None;
        if name.is_empty() || name == self.global_name(&agent_id) {
            cx.notify();
            return;
        }
        let task = invoke::<String>(cx, "rename_agent", json!({ "agentId": agent_id, "name": name }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(saved) => {
                    this.toast(format!("已改名为「{saved}」"), false, cx);
                    this.reload_agents_and_leader(cx);
                }
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn pick_default_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.services.picking_workspace {
            return;
        }
        self.services.picking_workspace = true;
        cx.notify();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择默认工作文件夹".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await.ok().and_then(|r| r.ok()).flatten().and_then(|v| v.into_iter().next());
            let _ = this.update_in(cx, |this, window, cx| {
                this.services.picking_workspace = false;
                if let Some(path) = picked {
                    let text = path.to_string_lossy().to_string();
                    if let Some(inp) = this.services.workspace_input.clone() {
                        inp.update(cx, |s, cx| s.set_value(text, window, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_default_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(inp) = self.services.workspace_input.clone() else { return };
        let trimmed = inp.read(cx).value().trim().to_string();
        let path = if trimmed.is_empty() { None } else { Some(trimmed) };
        let is_some = path.is_some();
        let task = invoke::<()>(cx, "set_default_workspace", json!({ "path": path }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => this.toast(
                    if is_some {
                        "默认工作文件夹已保存，之后新开的私聊会话生效"
                    } else {
                        "已改回同席数据目录"
                    },
                    false,
                    cx,
                ),
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn save_hermes_profile(&mut self, cx: &mut Context<Self>) {
        let selected = self.services.hermes_selected.clone();
        let profile = if selected.is_empty() { None } else { Some(selected.clone()) };
        let task = invoke::<()>(cx, "set_hermes_profile", json!({ "profile": profile }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    let msg = if selected.is_empty() {
                        "Hermes 默认改用 Hermes 自带的默认 profile，重新连接后生效".into()
                    } else {
                        format!("Hermes 默认改用 profile「{selected}」，重新连接后生效")
                    };
                    this.toast(msg, false, cx);
                    this.load_hermes_profiles(cx);
                    this.refresh_service_inventory(cx);
                }
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn export_diagnostics_cmd(&mut self, cx: &mut Context<Self>) {
        if self.services.exporting_diag {
            return;
        }
        self.services.exporting_diag = true;
        cx.notify();
        let task = invoke::<String>(cx, "export_diagnostics", json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.exporting_diag = false;
                match res {
                    Ok(path) => this.toast(format!("诊断已存到 {path}"), false, cx),
                    Err(err) if is_desktop_only_error(&err) => {
                        this.toast("导出诊断仅在桌面本地模式可用", false, cx);
                    }
                    Err(err) => this.toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn check_app_update_cmd(&mut self, cx: &mut Context<Self>) {
        if self.services.checking_app_update {
            return;
        }
        self.services.checking_app_update = true;
        cx.notify();
        let task = invoke::<Option<AppUpdate>>(cx, "check_app_update", json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.checking_app_update = false;
                match res {
                    Ok(Some(update)) => {
                        this.services.app_update = Some(update.clone());
                        this.services.app_update_modal = Some(AppUpdateModal {
                            update,
                            busy: false,
                            error: String::new(),
                        });
                    }
                    Ok(None) => this.toast("已是最新版本", false, cx),
                    Err(err) => this.toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_app_update_cmd(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.services.app_update_modal.as_mut() else { return };
        if modal.busy {
            return;
        }
        modal.busy = true;
        modal.error.clear();
        let update = modal.update.clone();
        cx.notify();
        let task = invoke::<()>(cx, "apply_app_update", json!({ "update": update }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(m) = this.services.app_update_modal.as_mut() {
                    m.busy = false;
                    if let Err(err) = res {
                        m.error = if is_desktop_only_error(&err) {
                            "应用内自动更新仅在桌面本地模式可用".into()
                        } else {
                            err
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_remote_gateway(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.services.remote_busy {
            return;
        }
        if !enabled {
            self.services.remote_reset_armed = false;
        }
        self.services.remote_busy = true;
        cx.notify();
        let task = invoke::<RemoteGatewayStatus>(cx, "set_remote_gateway", json!({ "enabled": enabled }));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.services.remote_busy = false;
                match res {
                    Ok(status) => this.apply_remote_status(status, window, cx),
                    Err(err) if is_desktop_only_error(&err) => {
                        this.services.remote_gateway_desktop_only = true;
                        this.toast("远程访问网关开关仅在桌面本地模式可用", false, cx);
                    }
                    Err(err) => this.toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_remote_gateway_token_cmd(&mut self, cx: &mut Context<Self>) {
        if !self.services.remote_reset_armed {
            self.services.remote_reset_armed = true;
            cx.notify();
            return;
        }
        self.services.remote_reset_armed = false;
        self.services.remote_busy = true;
        cx.notify();
        let task = invoke::<RemoteGatewayStatus>(cx, "reset_remote_gateway_token", json!({}));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.services.remote_busy = false;
                match res {
                    Ok(status) => {
                        this.services.remote_gateway = Some(status);
                        this.toast("令牌已重置，请把新地址发到手机", false, cx);
                    }
                    Err(err) if is_desktop_only_error(&err) => {
                        this.services.remote_gateway_desktop_only = true;
                        this.toast("令牌重置仅在桌面本地模式可用", false, cx);
                    }
                    Err(err) => this.toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_all_installed(&mut self, cx: &mut Context<Self>) {
        if self.services.connecting_all {
            return;
        }
        let ids: Vec<String> = self
            .services
            .envs
            .iter()
            .filter(|e| e.installed && self.runtimes.get(&e.id).is_none_or(|r| r.connection != "connected"))
            .map(|e| e.id.clone())
            .collect();
        if ids.is_empty() {
            return self.toast("已安装的成员都已连接", false, cx);
        }
        self.services.connecting_all = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut connected_count = 0usize;
            for id in ids {
                let base = base_agent(&id).to_string();
                let key = harness_key(&base);
                let Ok(task) = this.update(cx, |_, cx| invoke::<RuntimeSnapshot>(cx, format!("connect_{key}"), json!({}))) else {
                    break;
                };
                match task.await {
                    Ok(snap) => {
                        connected_count += 1;
                        remember_pick(&base, true);
                        let _ = this.update(cx, |this, cx| this.adopt_runtime(&id, snap, cx));
                    }
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| {
                            let who = this.global_name(&id);
                            this.toast(format!("{who}：{err}"), true, cx);
                        });
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.services.connecting_all = false;
                this.refresh_service_inventory(cx);
                if connected_count > 0 {
                    this.toast(format!("已接入 {connected_count} 位成员"), false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_all_installed(&mut self, cx: &mut Context<Self>) {
        if self.services.updating_all {
            return;
        }
        if self.services.envs.is_empty() && self.services.scanning {
            return self.toast("正在扫描本机成员，请稍候…", false, cx);
        }
        let ids: Vec<String> = self
            .agents
            .iter()
            .filter(|a| a.id != "albion-wsl" && self.services.envs.iter().any(|e| e.id == a.id && e.installed))
            .map(|a| a.id.clone())
            .collect();
        if ids.is_empty() {
            return self.toast("没有可更新的已安装成员", false, cx);
        }
        self.services.updating_all = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            for id in ids {
                let Ok(task) = this.update(cx, |this, cx| {
                    this.services.service_pending.insert(id.clone(), "update".into());
                    cx.notify();
                    invoke::<RuntimeSnapshot>(cx, "update_service", json!({ "serviceId": id }))
                }) else {
                    break;
                };
                let res = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.services.service_pending.remove(&id);
                    match res {
                        Ok(snap) => {
                            let name = this.global_name(&id);
                            this.adopt_runtime(&id, snap, cx);
                            this.services.service_checks.remove(&id);
                            this.toast(format!("{name} 已更新并接入"), false, cx);
                        }
                        Err(err) => {
                            let msg = if is_desktop_only_error(&err) {
                                "批量更新仅在桌面本地模式可用".into()
                            } else {
                                format!("{}：{err}", this.global_name(&id))
                            };
                            this.toast(msg, true, cx);
                        }
                    }
                    cx.notify();
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.services.updating_all = false;
                this.scan_agents_cmd(false, cx);
                this.refresh_service_inventory(cx);
                this.refresh_managed_update_statuses(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_companion_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = invoke::<CompanionView>(cx, "companion_config", json!({}));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(cfg) => {
                    let sub_val = if cfg.subtitle == "待配置" { String::new() } else { cfg.subtitle.clone() };
                    let secret_ph = if cfg.has_secret { "已保存，留空表示不改" } else { "sk-…" };
                    let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如：阿尔比恩").default_value(cfg.name));
                    let subtitle_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如：WSL 本机服务").default_value(sub_val));
                    let persona_input = cx.new(|cx| TextareaState::new(window, cx).placeholder("她是……说话的语气……你们的关系……").default_value(cfg.persona.unwrap_or_default()));
                    let name_for_sub = name_input.clone();
                    let sub_for_sub = subtitle_input.clone();
                    let persona_for_sub = persona_input.clone();
                    let subs = vec![
                        cx.subscribe_in(&name_input, window, move |_, _, ev: &InputEvent, window, cx| {
                            if matches!(ev, InputEvent::Change) {
                                let v = name_for_sub.read(cx).value().to_string();
                                if v.chars().count() > COMPANION_NAME_MAX_CHARS {
                                    let capped: String = v.chars().take(COMPANION_NAME_MAX_CHARS).collect();
                                    name_for_sub.update(cx, |s, cx| s.set_value(capped, window, cx));
                                }
                                cx.notify();
                            }
                        }),
                        cx.subscribe_in(&subtitle_input, window, move |_, _, ev: &InputEvent, window, cx| {
                            if matches!(ev, InputEvent::Change) {
                                let v = sub_for_sub.read(cx).value().to_string();
                                if v.chars().count() > COMPANION_SUBTITLE_MAX_CHARS {
                                    let capped: String = v.chars().take(COMPANION_SUBTITLE_MAX_CHARS).collect();
                                    sub_for_sub.update(cx, |s, cx| s.set_value(capped, window, cx));
                                }
                            }
                        }),
                        cx.subscribe_in(&persona_input, window, move |_, _, ev: &InputEvent, window, cx| {
                            if matches!(ev, InputEvent::Change) {
                                let v = persona_for_sub.read(cx).value().to_string();
                                if v.chars().count() > COMPANION_PERSONA_MAX_CHARS {
                                    let capped: String = v.chars().take(COMPANION_PERSONA_MAX_CHARS).collect();
                                    persona_for_sub.update(cx, |s, cx| s.set_value(capped, window, cx));
                                }
                            }
                        }),
                    ];
                    let draft = CompanionDraft {
                        configured: cfg.configured,
                        avatar: cfg.avatar.clone(),
                        key_source: if cfg.key_source.is_empty() { "none".into() } else { cfg.key_source.clone() },
                        has_secret: cfg.has_secret,
                        guide_open: !cfg.configured,
                        testing: false,
                        saving: false,
                        test_ok: None,
                        test_message: String::new(),
                        test_models: Vec::new(),
                        error: String::new(),
                        name_input,
                        subtitle_input,
                        endpoint_input: cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:11434/v1").default_value(cfg.endpoint)),
                        secret_input: cx.new(|cx| InputState::new(window, cx).placeholder(secret_ph).masked(true)),
                        key_env_input: cx.new(|cx| InputState::new(window, cx).placeholder("DEEPSEEK_API_KEY").default_value(cfg.key_env.unwrap_or_default())),
                        key_file_input: cx.new(|cx| InputState::new(window, cx).placeholder(r"C:\Users\你\companion\.env").default_value(cfg.key_file.unwrap_or_default())),
                        key_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("API_KEY").default_value(cfg.key_name.unwrap_or_default())),
                        model_input: cx.new(|cx| InputState::new(window, cx).placeholder("deepseek-chat").default_value(cfg.model.unwrap_or_default())),
                        persona_input,
                        key_dropdown_open: false,
                        subs,
                    };
                    this.services.companion_modal = Some(draft);
                    cx.notify();
                }
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn build_companion_input(&self, cx: &App) -> Option<CompanionInput> {
        let d = self.services.companion_modal.as_ref()?;
        let val = |e: &Entity<InputState>| e.read(cx).value().to_string();
        let opt = |e: &Entity<InputState>| {
            let s = val(e);
            if s.trim().is_empty() { None } else { Some(s) }
        };
        let persona_s = d.persona_input.read(cx).value().to_string();
        let secret = val(&d.secret_input);
        Some(CompanionInput {
            name: val(&d.name_input),
            subtitle: opt(&d.subtitle_input),
            endpoint: val(&d.endpoint_input),
            key_source: d.key_source.clone(),
            key_env: opt(&d.key_env_input),
            key_file: opt(&d.key_file_input),
            key_name: opt(&d.key_name_input),
            secret: if d.key_source == "inline" {
                if secret.is_empty() { None } else { Some(secret) }
            } else {
                Some(String::new())
            },
            model: opt(&d.model_input),
            persona: if persona_s.trim().is_empty() { None } else { Some(persona_s) },
            avatar: Some(d.avatar.clone().unwrap_or_default()),
        })
    }

    fn test_companion_cmd(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.build_companion_input(cx) else { return };
        if let Err(err) = validate_companion_fields(
            &input.name,
            input.subtitle.as_deref(),
            &input.endpoint,
            input.persona.as_deref(),
        ) {
            if let Some(d) = self.services.companion_modal.as_mut() {
                d.test_ok = Some(false);
                d.test_message = err;
            }
            cx.notify();
            return;
        }
        if let Some(d) = self.services.companion_modal.as_mut() {
            d.testing = true;
            d.test_ok = None;
            d.test_message = "正在连接…".into();
        }
        cx.notify();
        let task = invoke::<Vec<String>>(cx, "test_companion", json!({ "config": input }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.services.companion_modal.as_mut() {
                    d.testing = false;
                    match res {
                        Ok(models) => {
                            let preview: Vec<_> = models.iter().take(6).cloned().collect();
                            let suffix = if models.len() > 6 { "…" } else { "" };
                            d.test_ok = Some(true);
                            d.test_message = format!("连上了 · {} 个模型：{}{suffix}", models.len(), preview.join("、"));
                            d.test_models = models;
                        }
                        Err(err) => {
                            d.test_ok = Some(false);
                            d.test_message = err;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_companion_cmd(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.build_companion_input(cx) else { return };
        if let Err(err) = validate_companion_fields(
            &input.name,
            input.subtitle.as_deref(),
            &input.endpoint,
            input.persona.as_deref(),
        ) {
            if let Some(d) = self.services.companion_modal.as_mut() {
                d.error = err;
            }
            cx.notify();
            return;
        }
        if let Some(d) = self.services.companion_modal.as_mut() {
            if d.saving {
                return;
            }
            d.saving = true;
            d.error.clear();
        }
        cx.notify();
        let task = invoke::<CompanionView>(cx, "save_companion", json!({ "config": input }));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(_) => {
                    this.services.companion_modal = None;
                    this.reload_agents_and_leader(cx);
                    this.toast("陪伴配置已保存，点「连接」就能聊了", false, cx);
                }
                Err(err) => {
                    if let Some(d) = this.services.companion_modal.as_mut() {
                        d.saving = false;
                        d.error = err;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn upload_companion_avatar(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择陪伴头像".into()),
        });
        cx.spawn(async move |this, cx| {
            let Some(path) = rx.await.ok().and_then(|r| r.ok()).flatten().and_then(|v| v.into_iter().next()) else {
                return;
            };
            let shrunk = cx.background_executor().spawn(async move { shrink_avatar_file(&path) }).await;
            let _ = this.update(cx, |this, cx| match shrunk {
                Ok(url) => {
                    if let Some(d) = this.services.companion_modal.as_mut() {
                        d.avatar = Some(url);
                    }
                    cx.notify();
                }
                Err(err) => this.toast(err, true, cx),
            });
        })
        .detach();
    }

    fn render_avatar_picker_pop(&self, target: &str, cx: &mut Context<Self>) -> AnyElement {
        let target_upload = target.to_string();
        let target_reset = target.to_string();
        let swatches = AVATAR_COLORS.iter().map(|&color| {
            let t = target.to_string();
            let c_val = format!("color:{color}");
            let hex = parse_color_hex(color);
            div()
                .id(SharedString::from(format!("av-swatch-{t}-{color}")))
                .size(px(30.))
                .rounded(px(8.))
                .bg(rgba(hex))
                .border_1()
                .border_color(rgba(0xffffff59))
                .cursor_pointer()
                .hover(|d| d.shadow(vec![ui::ring(rgba(0xa598d880).into(), 2.0)]))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.save_avatar_value(t.clone(), Some(c_val.clone()), "已换成纯色头像", cx);
                }))
        });

        div()
            .id("avatar-picker-popover")
            .w(px(214.))
            .p(px(10.))
            .rounded(px(12.))
            .bg(rgba(0xfbfbfffa))
            .border_1()
            .border_color(rgba(0xffffffeb))
            .shadow(vec![BoxShadow {
                color: rgba(0x464a8238).into(),
                offset: point(px(0.), px(16.)),
                blur_radius: crate::ui::css_blur(40.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .gap(px(4.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .px(px(2.))
                    .pb(px(8.))
                    .mb(px(4.))
                    .border_b_1()
                    .border_color(rgba(LINE))
                    .children(swatches),
            )
            .child(
                div()
                    .id("av-upload-btn")
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(0x4b5373))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgba(0xece8fccc)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.upload_avatar_file(target_upload.clone(), cx);
                    }))
                    .child("上传图片"),
            )
            .child(
                div()
                    .id("av-reset-btn")
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(0x4b5373))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgba(0xece8fccc)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.save_avatar_value(target_reset.clone(), None, "已恢复默认头像", cx);
                    }))
                    .child("恢复默认头像"),
            )
            .into_any_element()
    }

    fn render_service_card(
        &mut self,
        agent: &Agent,
        btn: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = agent.id.clone();
        let companion = id == "albion-wsl";
        let managed = MANAGED_SERVICES.contains(&id.as_str());
        let is_desktop = transport::supports_desktop_only(cx);
        let env = self.services.envs.iter().find(|e| e.id == id).cloned();
        let info = self.services.inventory.get(&id).cloned();
        let snapshot = self.runtimes.get(base_agent(&id)).cloned();
        let connection = snapshot
            .as_ref()
            .map(|s| s.connection.as_str())
            .or_else(|| info.as_ref().map(|i| i.connection.as_str()))
            .unwrap_or("disconnected");
        let busy = snapshot
            .as_ref()
            .is_some_and(|s| {
                s.connection == "connecting"
                    || s.runs.iter().any(|r| matches!(r.record.status.as_str(), "starting" | "running" | "cancelling"))
            })
            || info.as_ref().is_some_and(|i| i.busy);
        let pulse = self.motion.pulse_01(motion::PULSE_MEMBER_MS);
        let pending_action = self.services.service_pending.get(&id).cloned();
        let locked = pending_action.is_some();

        let face = self.agent_face(&id);
        let av_target = format!("agent:{id}");
        let av_open = self.services.open_avatar_target.as_deref() == Some(av_target.as_str());
        let renaming = self.services.renaming_agent.as_deref() == Some(id.as_str());
        let aid_av = av_target.clone();
        let aid_rename = id.clone();
        let aname = agent.name.clone();
        let card_group: SharedString = format!("svc-card-grp-{id}").into();

        let head = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .relative()
                    .child({
                        let av_group: SharedString = format!("av-btn-grp-{id}").into();
                        div()
                            .id(SharedString::from(format!("av-btn-{id}")))
                            .group(av_group.clone())
                            .relative()
                            .rounded(px(13.))
                            .cursor_pointer()
                            .hover(|d| d.shadow(vec![ui::ring(btn.opacity(0.65), 2.0)]))
                            .tooltip(ui::hover_tip("点击更换头像"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.services.open_menu_agent = None;
                                this.services.hermes_dropdown_open = false;
                                this.services.open_avatar_target = if this.services.open_avatar_target.as_deref() == Some(aid_av.as_str()) {
                                    None
                                } else {
                                    Some(aid_av.clone())
                                };
                                cx.notify();
                            }))
                            .child(ui::face(&face, 45., 13., 1.5))
                            .child(
                                div()
                                    .absolute()
                                    .right(px(-3.))
                                    .bottom(px(-3.))
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(white())
                                    .border_1()
                                    .border_color(rgba(LINE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .opacity(0.)
                                    .group_hover(av_group, |d| d.opacity(1.))
                                    .child(icon("camera", 10., rgb(0x5d6788))),
                            )
                    })
                    .when(av_open, |d| {
                        d.child(deferred(div().absolute().top(px(52.)).left_0().child(self.render_avatar_picker_pop(&av_target, cx))).with_priority(1))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(if renaming {
                        div()
                            .id(SharedString::from(format!("agent-rename-{id}")))
                            .h(px(28.))
                            .px(px(6.))
                            .rounded(px(6.))
                            .bg(rgba(0xffffffe6))
                            .border_1()
                            .border_color(btn)
                            .flex()
                            .items_center()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                if ev.keystroke.key.as_str().eq_ignore_ascii_case("escape") {
                                    this.services.renaming_agent = None;
                                    this.services.rename_input = None;
                                    this.services.rename_sub = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .when_some(self.services.rename_input.as_ref(), |d, inp| {
                                d.child(div().flex_1().min_w_0().child(Input::new(inp).appearance(false).text_size(px(14.))))
                            })
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgba(INK))
                                    .child(agent.name.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("rename-btn-{id}")))
                                    .size(px(24.))
                                    .rounded(px(7.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.))
                                    .text_color(rgb(0x9a97c2))
                                    .opacity(0.)
                                    .group_hover(card_group.clone(), |d| d.opacity(1.))
                                    .cursor_pointer()
                                    .hover(|d| d.opacity(1.).bg(rgba(0xffffffcc)).text_color(rgb(0x6c62a8)))
                                    .tooltip(ui::hover_tip("重命名成员"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_rename_agent(aid_rename.clone(), aname.clone(), window, cx);
                                    }))
                                    .child("✎"),
                            )
                            .into_any_element()
                    })
                    .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(0x7f86a3)).child(agent.subtitle.clone())),
            )
            .child(div().self_start().text_size(px(12.)).text_color(rgb(0x959da8)).child(agent.location.clone()));

        // 安装行：扫描还没回来时，先用 service_inventory / runtimes 已有真实版本与连接状态兜底，避免全卡死在「扫描中…」。
        let inv_installed_ver = info.as_ref().and_then(|i| i.installed_version.as_deref()).filter(|s| !s.is_empty());
        let rt_ver = info
            .as_ref()
            .and_then(|i| i.runtime_version.as_deref())
            .or_else(|| snapshot.as_ref().and_then(|s| s.version.as_deref()))
            .filter(|s| !s.is_empty());
        let has_exec = info.as_ref().and_then(|i| i.executable.as_deref()).is_some()
            || snapshot.as_ref().and_then(|s| s.executable.as_deref()).is_some();

        let (install_label, install_text, install_ok) = if companion {
            ("接入", "你自己的陪伴服务（OpenAI 兼容接口）".to_string(), true)
        } else if let Some(e) = &env {
            let st = if e.installed {
                format!("已安装{}", e.version.as_deref().map(|v| format!(" · {v}")).unwrap_or_default())
            } else {
                "未安装".into()
            };
            let miss = e.missing.as_deref().map(|m| format!(" · {m}")).unwrap_or_default();
            ("安装", format!("{st}{miss}"), e.installed)
        } else if let Some(v) = inv_installed_ver {
            ("安装", format!("已安装 · {}", v.trim_start_matches(['v', 'V'])), true)
        } else if connection == "connected" {
            let suffix = rt_ver
                .map(|v| format!(" · {}", v.trim_start_matches(['v', 'V'])))
                .unwrap_or_default();
            ("安装", format!("已安装{suffix}"), true)
        } else if has_exec {
            ("安装", "已安装".into(), true)
        } else if !self.services.scanning && self.services.scan_error.is_some() {
            ("安装", "未检测到".into(), false)
        } else {
            ("安装", "扫描中…".into(), false)
        };

        // 连接行（main.ts 2567）：连接 · 状态点 · 标签[ · 运行中] · 右侧运行版本 · 未验证版本
        let conn_label = match connection {
            "connected" => "接口已连接",
            "connecting" => "正在连接",
            _ => "未连接",
        };
        let conn_detail = format!("{conn_label}{}", if busy { " · 运行中" } else { "" });
        let ver_text = service_version_text(info.as_ref(), snapshot.as_ref());
        let unverified = info.as_ref().is_some_and(|i| i.verified == Some(false));

        // 更新行
        let check_saved = self.services.service_checks.get(&id).cloned();
        let update_badge = check_saved
            .as_ref()
            .map(|c| c.badge.clone())
            .unwrap_or_else(|| update_state_label(info.as_ref().map(|i| i.update_state.as_str()).unwrap_or("unchecked")).to_string());

        let exec_tip = env
            .as_ref()
            .and_then(|e| e.executable.clone())
            .or_else(|| info.as_ref().and_then(|i| i.executable.clone()))
            .or_else(|| snapshot.as_ref().and_then(|s| s.executable.clone()));
        let check_tip = check_saved.as_ref().map(|c| c.tip.clone()).filter(|s| !s.is_empty());

        // theme.css 478 / 1087: 去掉卡中卡白框，无背景、无边框、无水平内边距。
        let facts = div()
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .id(SharedString::from(format!("svc-inst-row-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(exec_tip, |d, tip| d.tooltip(ui::hover_tip(tip)))
                    .child(div().w(px(30.)).flex_none().text_size(px(12.)).text_color(rgb(0x7f86a3)).child(install_label))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(if install_ok { rgb(0x4f8a6c) } else { rgb(0xa06a5a) })
                            .child(install_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(30.)).flex_none().text_size(px(12.)).text_color(rgb(0x7f86a3)).child("连接"))
                    .child(
                        ui::ringed_dot(
                            7.,
                            if connection == "connected" { rgb(0x4a9f7b) } else { rgb(0xc6c9d8) },
                            (connection == "connected").then(|| (rgba(0x4a9f7b24).into(), 3.0)),
                        )
                        .when(busy, |d| d.opacity(0.55 + 0.45 * pulse)),
                    )
                    .child(div().flex_none().text_size(px(12.)).text_color(rgb(0x4b5373)).child(conn_detail))
                    .child(div().flex_1().min_w_0().truncate().text_right().text_size(px(12.)).text_color(rgb(0x7f86a3)).child(ver_text))
                    .when(unverified, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(rgb(0xf6ecdf))
                                .text_size(px(10.5))
                                .text_color(rgb(0xa06a2c))
                                .child("未验证版本"),
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("svc-upd-row-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(check_tip, |d, tip| d.tooltip(ui::hover_tip(tip)))
                    .child(div().w(px(30.)).flex_none().text_size(px(12.)).text_color(rgb(0x7f86a3)).child("更新"))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(rgb(0x4b5373)).child(update_badge)),
            );

        // Hermes 默认 profile（仅桌面）
        let hermes_profile_row = (id == "hermes-win" && is_desktop).then(|| {
            let options = self.services.hermes_profiles.as_ref().map(|p| p.options.clone()).unwrap_or_default();
            let current_sel = self.services.hermes_selected.clone();
            let open = self.services.hermes_dropdown_open;
            let display = if current_sel.is_empty() { "Hermes 默认".to_string() } else { current_sel.clone() };
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().text_size(px(12.)).text_color(rgb(0x8a90a8)).child("默认 profile"))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .child(
                            // .hermes-profile select（theme.css:470）：32px 高、8px 圆角、白 85% 底、rgb(205 205 228 / .8) 边框。
                            div()
                                .id("hermes-profile-select")
                                .h(px(32.))
                                .px(px(8.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffffd9))
                                .border_1()
                                .border_color(rgba(0xcdcde4cc))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.))
                                .text_color(rgb(0x4b5373))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.services.open_menu_agent = None;
                                    this.services.open_avatar_target = None;
                                    this.services.hermes_dropdown_open = !this.services.hermes_dropdown_open;
                                    cx.notify();
                                }))
                                .child(div().min_w_0().truncate().child(display))
                                .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("⌄")),
                        )
                        .when(open, |d| {
                            let mut items = vec![String::new()];
                            for o in options {
                                if !items.contains(&o) {
                                    items.push(o);
                                }
                            }
                            if !current_sel.is_empty() && !items.contains(&current_sel) {
                                items.push(current_sel.clone());
                            }
                            let list_el = div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .children(items.into_iter().map(|opt| {
                                    let label = if opt.is_empty() { "Hermes 默认".into() } else { opt.clone() };
                                    let selected = opt == current_sel;
                                    div()
                                        .id(SharedString::from(format!("hp-{label}")))
                                        .px(px(8.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .text_size(px(12.))
                                        .text_color(if selected { rgba(INK) } else { rgb(0x4b5373) })
                                        .when(selected, |d| d.bg(btn.opacity(0.14)))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xa598d81f)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.services.hermes_selected = opt.clone();
                                            this.services.hermes_dropdown_open = false;
                                            cx.notify();
                                        }))
                                        .child(label)
                                }));
                            d.child(ui::dropdown_overlay("hermes-profile-menu", 36.0, 180.0, 200.0, list_el.into_any_element()))
                        }),
                )
                .child(flat_btn("hermes-profile-apply", "切换", false).on_click(cx.listener(|this, _, _, cx| this.save_hermes_profile(cx))))
        });

        // 动作按钮行（3 列等宽，扁平无框文字按钮）
        let show_install = !companion && env.as_ref().is_some_and(|e| !e.installed) && !install_ok;
        let btn1: AnyElement = if show_install {
            let aid = id.clone();
            primary_button(SharedString::from(format!("svc-install-{id}")), btn, "下载安装", locked)
                .h(px(32.))
                .rounded(px(8.))
                .justify_center()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.services.install_confirm_agent = Some(aid.clone());
                    cx.notify();
                }))
                .into_any_element()
        } else {
            let gname = self.global_name(&id);
            let label = match connection {
                "connected" => format!("断开 {gname}"),
                "connecting" => "正在连接…".into(),
                _ => format!("连接 {gname}"),
            };
            let disabled = locked || connection == "connecting";
            let is_connect = connection != "connected";
            let aid = id.clone();
            flat_btn(SharedString::from(format!("svc-conn-{id}")), label, disabled)
                .when(!disabled, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        this.connect_or_disconnect_service(aid.clone(), is_connect, cx);
                    }))
                })
                .into_any_element()
        };

        let btn2: AnyElement = if companion {
            flat_btn(SharedString::from(format!("svc-comp-{id}")), "配置陪伴", locked)
                .when(!locked, |d| {
                    d.on_click(cx.listener(|this, _, window, cx| this.open_companion_modal(window, cx)))
                })
                .into_any_element()
        } else {
            let label = if pending_action.as_deref() == Some("update") { "更新中…" } else { "更新" };
            let aid = id.clone();
            flat_btn(SharedString::from(format!("svc-upg-{id}")), label, locked)
                .when(!locked, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| this.update_service_cmd(aid.clone(), cx)))
                })
                .into_any_element()
        };

        let menu_open = self.services.open_menu_agent.as_deref() == Some(id.as_str());
        let aid_menu = id.clone();
        let checking = self.services.busy_checks.contains(&id);
        let restarting = self.services.busy_restarts.contains(&id);
        let refreshing_models = self.services.busy_models.contains(&id);
        let rollback_avail = self.services.service_updates.get(&id).is_some_and(|s| s.rollback_available);
        let rollback_label = if pending_action.as_deref() == Some("rollback") { "回退中…" } else { "回退上一版" };
        let env_installed = env.as_ref().is_some_and(|e| e.installed) || install_ok;
        let docs_url = env
            .as_ref()
            .map(|e| e.docs.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_docs_url(&id).to_string());

        let menu_item = |mid: String, label: &str, disabled: bool| {
            div()
                .id(SharedString::from(mid))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(8.))
                .text_size(px(12.))
                .text_color(if disabled { rgb(0xb2b5c8) } else { rgb(0x4b5373) })
                .when(!disabled, |d| d.cursor_pointer().hover(|d| d.bg(rgba(0xece8fccc))))
                .child(label.to_string())
        };

        let more_btn = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                flat_btn(SharedString::from(format!("svc-more-{id}")), if menu_open { "更多  ⌃" } else { "更多  ⌄" }, locked)
                    .when(!locked, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.services.open_avatar_target = None;
                            this.services.hermes_dropdown_open = false;
                            this.services.open_menu_agent = if this.services.open_menu_agent.as_deref() == Some(aid_menu.as_str()) {
                                None
                            } else {
                                Some(aid_menu.clone())
                            };
                            cx.notify();
                        }))
                    }),
            )
            .when(menu_open, |d| {
                let aid_chk = id.clone();
                let aid_mod = id.clone();
                let aid_rst = id.clone();
                let aid_setup = id.clone();
                let aid_rb = id.clone();
                let docs = docs_url.clone();
                d.child(
                    deferred(
                        div()
                            .id(SharedString::from(format!("svc-menu-pop-{id}")))
                            .absolute()
                            .right_0()
                            .bottom(px(38.))
                            .w(px(176.))
                            .p(px(6.))
                            .rounded(px(12.))
                            .bg(rgba(0xfbfbfffa))
                            .border_1()
                            .border_color(rgba(0xffffffeb))
                            .shadow(vec![BoxShadow {
                                color: rgba(0x464a8233).into(),
                                offset: point(px(0.), px(16.)),
                                blur_radius: crate::ui::css_blur(40.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                menu_item(format!("m-chk-{id}"), if checking { "检查中…" } else { "检查更新" }, checking || connection == "connecting")
                                    .when(!checking && connection != "connecting", |d| {
                                        d.on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.services.open_menu_agent = None;
                                            this.check_service_update_cmd(aid_chk.clone(), cx);
                                        }))
                                    }),
                            )
                            .when(connection == "connected", |d| {
                                d.child(
                                    menu_item(format!("m-mod-{id}"), if refreshing_models { "刷新中…" } else { "刷新模型" }, refreshing_models)
                                        .when(!refreshing_models, |d| {
                                            d.on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.services.open_menu_agent = None;
                                                this.refresh_models_cmd(aid_mod.clone(), cx);
                                            }))
                                        }),
                                )
                                .child(
                                    menu_item(format!("m-rst-{id}"), if restarting { "重启中…" } else { "重启" }, restarting)
                                        .when(!restarting, |d| {
                                            d.on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.services.open_menu_agent = None;
                                                this.restart_service_cmd(aid_rst.clone(), cx);
                                            }))
                                        }),
                                )
                            })
                            .when(!companion, |d| {
                                d.child(
                                    menu_item(format!("m-setup-{id}"), "登录 / 初次配置", !env_installed)
                                        .when(env_installed, |d| {
                                            d.on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.services.open_menu_agent = None;
                                                this.setup_agent_cmd(aid_setup.clone(), cx);
                                            }))
                                        }),
                                )
                                .when(!docs.is_empty(), |d| {
                                    d.child(menu_item(format!("m-docs-{id}"), "官方说明", false).on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.services.open_menu_agent = None;
                                        cx.open_url(&docs);
                                    })))
                                })
                            })
                            .when(managed, |d| {
                                d.child(
                                    menu_item(format!("m-rb-{id}"), rollback_label, !rollback_avail || locked)
                                        .when(rollback_avail && !locked, |d| {
                                            d.on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.services.open_menu_agent = None;
                                                this.rollback_service_cmd(aid_rb.clone(), cx);
                                            }))
                                        }),
                                )
                            }),
                    )
                    .with_priority(1),
                )
            });

        // 受管更新版本行（DSH / Codex）
        let managed_lines = managed
            .then(|| self.services.service_updates.get(&id))
            .flatten()
            .map(|st| {
                let mut lines = Vec::new();
                if let Some(av) = &st.active_version {
                    lines.push(format!("当前 v{}", av.trim_start_matches(['v', 'V'])));
                }
                if let Some(cv) = &st.candidate_version {
                    lines.push(format!("候选 v{} · 已验证接口待启用", cv.trim_start_matches(['v', 'V'])));
                }
                if st.rollback_available {
                    if let Some(pv) = &st.previous_version {
                        lines.push(format!("可回退到 v{}", pv.trim_start_matches(['v', 'V'])));
                    }
                }
                lines
            })
            .filter(|l| !l.is_empty());

        div()
            .id(SharedString::from(format!("svc-card-{id}")))
            .group(card_group)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(20.))
            .rounded(px(18.))
            .bg(rgba(0xffffff4d))
            .child(head)
            .child(
                div()
                    .max_h(px(41.))
                    .overflow_hidden()
                    .text_size(px(12.))
                    .line_height(px(20.4))
                    .text_color(rgb(0x8a90a8))
                    .child(agent.role.clone()),
            )
            .child(facts)
            .children(hermes_profile_row)
            .when_some(managed_lines, |d, lines| {
                d.child(
                    div()
                        .px(px(12.))
                        .flex()
                        .flex_wrap()
                        .gap(px(12.))
                        .text_size(px(12.))
                        .text_color(rgb(0x7f86a3))
                        .children(lines.into_iter().map(|l| div().child(l))),
                )
            })
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(btn1))
                    .child(div().flex_1().min_w_0().child(btn2))
                    .child(more_btn),
            )
            .into_any_element()
    }

    pub fn services_page(&mut self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.ensure_services_loaded(window, cx);
        let btn = self.btn;
        let is_desktop = transport::supports_desktop_only(cx);
        let single_col = f32::from(window.viewport_size().width) <= 600.0;

        let header = page_header(
            narrow,
            div().text_size(px(17.)).line_height(px(25.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("成员与服务"),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    // 页头次级按钮（theme.css:1074-1075）：.chat-header .header-actions .secondary 常态透明无边框，
                    // 悬停才浮出白 55% 底——:904 的白 40% 底被这条更靠后的规则覆盖掉了。
                    header_button("update-all-btn", if self.services.updating_all { "更新中…" } else { "全部更新" })
                        .tooltip(ui::hover_tip("检查并更新所有已安装成员"))
                        .when(!self.services.updating_all, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.update_all_installed(cx)))
                        }),
                )
                .when(is_desktop, |d| {
                    d.child(
                        header_button("export-diag-btn", if self.services.exporting_diag { "导出中…" } else { "导出诊断" })
                            .tooltip(ui::hover_tip("导出本机运行与连接诊断包"))
                            .when(!self.services.exporting_diag, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.export_diagnostics_cmd(cx)))
                            }),
                    )
                })
                .child(
                    // main.ts:2793：<button id="back-to-chat" class="secondary">${icon('chat')}返回会话</button>
                    // → .chat-header .header-actions .secondary（theme.css:1074-1075）：常态透明无边框，悬停白 55%；
                    // padding 7px 12px、8px 圆角、图标与字间距 8px、11px 字（theme.css:118、styles.css:184/185）。
                    // Tauri 用的是 chat 图标，不是左箭头。
                    div()
                        .id("back-to-chat-btn")
                        .h(px(32.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(11.))
                        .text_color(rgb(0x5d6788))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgba(0xffffff8c)))
                        .tooltip(ui::hover_tip("返回对话页面"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.screen = Screen::Chat;
                            cx.notify();
                        }))
                        .child(icon("chat", 14., rgb(0x5d6788)))
                        .child("返回会话"),
                ),
        );

        // 1. 接入成员横幅（.setup-center）
        let ready = self.services.envs.iter().filter(|e| e.installed).count();
        let total = self.services.envs.len();
        let auto_on = auto_connect_enabled();
        let setup_headline = if total > 0 {
            format!("本机找到 {ready}/{total} 位成员")
        } else if self.services.scan_error.is_some() && !self.services.scanning {
            "本机成员扫描暂不可用".into()
        } else {
            "正在扫描本机…".into()
        };
        let setup_banner = div()
            .mb(px(26.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(14.))
            .py(px(18.))
            .px(px(20.))
            .rounded(px(18.))
            .bg(rgba(0xffffff4d))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("接入成员"))
                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x3f4766)).child(setup_headline))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("装好的成员自动连上；没装的点「下载安装」。")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("auto-connect-toggle")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(rgb(0x4b5373))
                            .cursor_pointer()
                            .tooltip(ui::hover_tip("打开同席时自动连接已安装且记得的成员"))
                            .on_click(cx.listener(|_, _, _, cx| {
                                set_auto_connect(!auto_connect_enabled());
                                cx.notify();
                            }))
                            .child(ui::checkbox("auto-connect-box", auto_on, btn, false))
                            .child("启动时自动接入"),
                    )
                    .child(
                        flat_btn("setup-rescan", "重新扫描", self.services.scanning)
                            .tooltip(ui::hover_tip("重新检测本机可连接的成员"))
                            .when(!self.services.scanning, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.scan_agents_cmd(true, cx)))
                            }),
                    )
                    .child(
                        primary_button(
                            "setup-connect-all",
                            btn,
                            if self.services.connecting_all { "正在接入…" } else { "接入已安装的成员" },
                            ready == 0 || self.services.connecting_all,
                        )
                        .h(px(34.))
                        .rounded(px(8.))
                        .tooltip(ui::hover_tip("一键连接所有已安装的成员"))
                        .when(ready > 0 && !self.services.connecting_all, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.connect_all_installed(cx)))
                        }),
                    ),
            );

        // 2. 你的头像（.self-avatar-row）
        // 走 faces 缓存（换头像时清 "user"）：这页有呼吸点时每帧重画，SVG 头像每帧重新栅格化、在 GPU 图集里攒新图。
        let user_face = match self.faces.get("user") {
            Some(face) => face.clone(),
            None => {
                let face = Rc::new(ui::face_of(self.own.user.as_deref().or(Some("color:#7f86a3")), "你"));
                self.faces.insert("user".into(), face.clone());
                face
            }
        };
        let user_av_open = self.services.open_avatar_target.as_deref() == Some("user");
        let self_avatar_row = div()
            .relative()
            .mb(px(18.))
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(18.))
            .py(px(14.))
            .rounded(px(18.))
            .bg(rgba(0xffffff4d))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("user-avatar-btn")
                            .group("user-avatar-grp")
                            .relative()
                            .rounded(px(13.))
                            .cursor_pointer()
                            .hover(|d| d.shadow(vec![ui::ring(btn.opacity(0.65), 2.0)]))
                            .tooltip(ui::hover_tip("点击更换你的头像"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.services.open_menu_agent = None;
                                this.services.hermes_dropdown_open = false;
                                this.services.open_avatar_target = if this.services.open_avatar_target.as_deref() == Some("user") {
                                    None
                                } else {
                                    Some("user".into())
                                };
                                cx.notify();
                            }))
                            .child(ui::face(&user_face, 45., 13., 1.5))
                            .child(
                                div()
                                    .absolute()
                                    .right(px(-3.))
                                    .bottom(px(-3.))
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(white())
                                    .border_1()
                                    .border_color(rgba(LINE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .opacity(0.)
                                    .group_hover("user-avatar-grp", |d| d.opacity(1.))
                                    .child(icon("camera", 10., rgb(0x5d6788))),
                            ),
                    )
                    .when(user_av_open, |d| {
                        d.child(deferred(div().absolute().top(px(52.)).left_0().child(self.render_avatar_picker_pop("user", cx))).with_priority(1))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("你的头像"))
                    .child(div().text_size(px(12.)).text_color(rgb(0x7f86a3)).child("在私聊、群聊和项目里代表你")),
            );

        // 3. 默认工作文件夹（.self-avatar-row.workspace-row）
        let workspace_row = div()
            .mb(px(18.))
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(10.))
            .px(px(18.))
            .py(px(14.))
            .rounded(px(18.))
            .bg(rgba(0xffffff4d))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child("默认工作文件夹"))
                    .child(div().text_size(px(12.)).line_height(px(19.)).text_color(rgb(0x7f86a3)).child("私聊没单独指定文件夹时，各成员各会话在这里分开建子文件夹；留空用同席数据目录")),
            )
            .when_some(self.services.workspace_input.as_ref(), |d, inp| {
                d.child(
                    div()
                        .w(px(260.))
                        .h(px(36.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .bg(rgba(0xffffff73))
                        .border_1()
                        .border_color(rgba(LINE))
                        .flex()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(Input::new(inp).appearance(false).text_size(px(12.)))),
                )
            })
            .when(is_desktop, |d| {
                let picking = self.services.picking_workspace;
                d.child(
                    flat_btn("workspace-pick-btn", if picking { "选择中…" } else { "选择…" }, picking)
                        .when(!picking, |b| b.on_click(cx.listener(|this, _, window, cx| this.pick_default_workspace(window, cx)))),
                )
            })
            .child(flat_btn("workspace-save-btn", "保存", false).on_click(cx.listener(|this, _, _, cx| this.save_default_workspace(cx))));

        // 4. 成员与服务卡片网格（.service-grid：宽屏 2 列等宽等高 gap 16，≤600px 单列）
        let agents = self.agents.clone();
        let cards: Vec<AnyElement> = agents
            .iter()
            .map(|a| self.render_service_card(a, btn, cx))
            .collect();
        let service_grid = if single_col {
            div().flex().flex_col().gap(px(16.)).children(cards)
        } else {
            let mut rows = Vec::new();
            let mut iter = cards.into_iter();
            loop {
                let first = iter.next();
                let Some(c1) = first else { break };
                let second = iter.next();
                rows.push(
                    div()
                        .w_full()
                        .flex()
                        .items_stretch()
                        .gap(px(16.))
                        .child(c1)
                        .child(second.unwrap_or_else(|| div().flex_1().min_w_0().into_any_element())),
                );
            }
            div().flex().flex_col().gap(px(16.)).children(rows)
        };

        // 5. 远程访问区块（仅桌面）
        let remote_card = is_desktop.then(|| self.render_remote_gateway_card(cx));

        // 6. 独立的本地数据（.storage-card）
        let db_path = if self.info.database_path.is_empty() {
            "本机数据目录（同席 Core）".into()
        } else {
            self.info.database_path.clone()
        };
        let storage_card = div()
            .mt(px(24.))
            .p(px(19.))
            .rounded(px(10.))
            .bg(rgba(0xffffff4d))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(icon("settings", 15., rgb(0x727d8c)))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(0x4b5373)).child("独立的本地数据"))
                    .child(div().ml_auto().text_size(px(11.)).text_color(rgb(0x7f86a3)).child(format!("v{}", self.info.version))),
            )
            .child(div().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child("会话与消息草稿保存到本机，现有 agent 的配置与服务不受影响。"))
            .child(div().font_family(MONO).text_size(px(11.)).text_color(rgb(0x838c99)).child(db_path));

        let pad_y = if narrow { 22. } else { 26. };
        let pad_x = if narrow { 20. } else { 30. };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .id("services-page-root")
                    .size_full()
                    .flex()
                    .flex_col()
                    .text_color(rgba(INK))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let changed = this.services.open_menu_agent.take().is_some()
                            || this.services.open_avatar_target.take().is_some()
                            || this.services.hermes_dropdown_open
                            || this.services.remote_reset_armed;
                        this.services.hermes_dropdown_open = false;
                        this.services.remote_reset_armed = false;
                        if changed {
                            cx.notify();
                        }
                    }))
                    .child(header)
                    .child(
                        div()
                            .id("services-content")
                            .track_scroll(&self.services.scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(pad_x))
                            .py(px(pad_y))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .child(setup_banner)
                                    .child(self_avatar_row)
                                    .child(workspace_row)
                                    .child(service_grid)
                                    .children(remote_card)
                                    .child(storage_card),
                            ),
                    ),
            )
    }

    fn render_remote_gateway_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let btn = self.btn;
        let desktop_only = self.services.remote_gateway_desktop_only;
        let missing = self.services.remote_gateway_missing;
        let status = self.services.remote_gateway.as_ref();
        let enabled = status.is_some_and(|s| s.enabled);
        let running = status.is_some_and(|s| s.running);
        let toggle_disabled = desktop_only || status.is_none() || self.services.remote_busy;

        let (status_text, is_error) = if desktop_only {
            ("远程访问网关仅在桌面核心进程内启用".into(), false)
        } else if let Some(st) = status {
            if let Some(err) = &st.error {
                (err.clone(), true)
            } else if st.running {
                match &st.address {
                    Some(addr) => (format!("运行中 · {addr}"), false),
                    None => ("运行中".into(), false),
                }
            } else if st.enabled {
                ("正在启动…".into(), false)
            } else {
                ("未开启".into(), false)
            }
        } else if missing {
            ("读不到远程访问状态，桌面可能需要更新".into(), true)
        } else {
            ("正在读取状态…".into(), false)
        };

        div()
            .mt(px(24.))
            .p(px(19.))
            .rounded(px(10.))
            .bg(rgba(0xffffff4d))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(icon("panel", 15., rgb(0x727d8c)))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(0x4b5373)).child("远程访问"))
                    .child(
                        div()
                            .id("remote-toggle-btn")
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .text_color(rgb(0x4b5373))
                            .when(toggle_disabled, |d| d.opacity(0.55))
                            .when(!toggle_disabled, |d| {
                                d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_remote_gateway(!enabled, window, cx);
                                }))
                            })
                            .child(ui::checkbox("remote-toggle-box", enabled, btn, toggle_disabled))
                            .child("允许手机访问"),
                    ),
            )
            .child(
                div()
                    .font_family(MONO)
                    .text_size(px(12.))
                    .text_color(if is_error { rgb(0xa56c5c) } else { rgb(0x666d8c) })
                    .child(status_text),
            )
            .when_some(self.services.remote_port_input.as_ref().filter(|_| !desktop_only), |d, inp| {
                let busy = self.services.remote_busy;
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_size(px(12.)).text_color(rgb(0x4b5373)).child("端口"))
                        .child(
                            div()
                                .w(px(96.))
                                .h(px(36.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .bg(rgba(0xffffff73))
                                .border_1()
                                .border_color(rgba(LINE))
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(Input::new(inp).appearance(false).text_size(px(12.)))),
                        )
                        .child(
                            flat_btn("remote-port-save-btn", "保存", busy)
                                .when(!busy, |d| d.on_click(cx.listener(|this, _, window, cx| this.save_remote_port(window, cx)))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(rgb(0x7f86a3))
                                .child("留空自动找一个可用端口，之后固定不变，手机配对一次就行"),
                        ),
                )
            })
            .when(running, |d| {
                let url = status.and_then(|s| s.url.clone());
                let reset_armed = self.services.remote_reset_armed;
                let busy = self.services.remote_busy;
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            flat_btn("remote-copy-btn", "复制访问地址", false)
                                .tooltip(ui::hover_tip("复制手机远程访问完整地址"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(u) = &url {
                                        cx.write_to_clipboard(ClipboardItem::new_string(u.clone()));
                                        this.toast("访问地址已复制，发到手机浏览器打开", false, cx);
                                    } else {
                                        this.toast("还没有可复制的地址", true, cx);
                                    }
                                })),
                        )
                        .child(
                            flat_btn(
                                "remote-reset-btn",
                                if reset_armed { "确认重置令牌？" } else { "重置令牌" },
                                busy,
                            )
                            .tooltip(ui::hover_tip("生成新的远程访问令牌"))
                            .when(!busy, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.reset_remote_gateway_token_cmd(cx);
                                }))
                            }),
                        ),
                )
                .when(reset_armed, |d| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(0xb5873a))
                            .child("再点一次确认重置：旧访问链接会立刻失效，已打开的手机页面需要重开新地址。"),
                    )
                })
            })
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(0x7f86a3))
                    .child("手机装 Tailscale 并登录同一账号，在同席 App 或手机浏览器里粘贴访问地址打开。"),
            )
            .into_any_element()
    }

    pub fn render_services_modals(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(el) = self.render_theme_modal(cx) {
            return Some(el);
        }
        if let Some(agent_id) = self.services.install_confirm_agent.clone() {
            return self.render_install_modal(&agent_id, cx);
        }
        if self.services.companion_modal.is_some() {
            return self.render_companion_modal(cx);
        }
        if self.services.app_update_modal.is_some() {
            return self.render_app_update_modal(cx);
        }
        if let Some(target) = self
            .services
            .open_avatar_target
            .as_ref()
            .filter(|t| t.starts_with("conversation:"))
            .cloned()
        {
            self.motion.open_overlay("avatar-modal", OverlayKind::Modal);
            let frame = self.motion.overlay_frame("avatar-modal");
            let pop = self.render_avatar_picker_pop(&target, cx);
            let inner = self.motion.apply_modal_in("avatar-modal", div().flex().justify_center().child(pop)).into_any_element();
            let el = ui::modal_shell(
                "conv-avatar-modal",
                268.0,
                "更换群头像",
                "",
                frame.backdrop_alpha,
                self.services.modal_guard.clone(),
                inner,
                cx.listener(|this, _, _, cx| {
                    this.services.open_avatar_target = None;
                    this.motion.close_overlay("avatar-modal");
                    cx.notify();
                }),
            );
            return Some(el.into_any_element());
        }
        None
    }

    fn render_install_modal(&mut self, agent_id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let env = self.services.envs.iter().find(|e| e.id == agent_id)?.clone();
        self.motion.open_overlay("install-modal", OverlayKind::Modal);
        let frame = self.motion.overlay_frame("install-modal");
        let btn = self.btn;
        let busy = self.services.install_busy;
        let aid = agent_id.to_string();
        let docs = env.docs.clone();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(11.5)).text_color(rgb(0x778190)).child("将执行"))
            .child(div().p(px(10.)).rounded(px(8.)).bg(rgba(0x282c42e6)).font_family(MONO).text_size(px(12.)).text_color(rgb(0xe8e6ff)).child(env.install_command))
            .when_some(env.missing, |d, m| d.child(div().text_size(px(12.)).text_color(rgb(0xa06a5a)).child(m)))
            .child(div().text_size(px(11.5)).text_color(rgb(0x778190)).child("装好后"))
            .child(div().p(px(10.)).rounded(px(8.)).bg(rgba(0x282c42e6)).font_family(MONO).text_size(px(12.)).text_color(rgb(0xe8e6ff)).child(env.setup_command))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(rgb(0x666d8c))
                    .child("安装来自官方源（")
                    .child(
                        div()
                            .id("install-docs-link")
                            .text_color(rgba(ACCENT2))
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&docs)))
                            .child(env.docs),
                    )
                    .child("）。完成后回到这里点「重新扫描」，同席会自动接上。"),
            )
            .child(
                div()
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .child(chip_btn("install-cancel-btn", "取消", false).on_click(cx.listener(|this, _, _, cx| {
                        this.services.install_confirm_agent = None;
                        this.motion.close_overlay("install-modal");
                        cx.notify();
                    })))
                    .child(
                        primary_button("install-go-btn", btn, if busy { "打开中…" } else { "打开终端安装" }, busy)
                            .h(px(34.))
                            .rounded(px(8.))
                            .when(!busy, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    this.services.install_busy = true;
                                    cx.notify();
                                    let task = invoke::<String>(cx, "install_agent", json!({ "agentId": aid }));
                                    cx.spawn(async move |this, cx| {
                                        let res = task.await;
                                        let _ = this.update(cx, |this, cx| {
                                            this.services.install_busy = false;
                                            match res {
                                                Ok(msg) => {
                                                    this.services.install_confirm_agent = None;
                                                    this.motion.close_overlay("install-modal");
                                                    let notice = if msg.trim().is_empty() {
                                                        "已打开终端安装，完成后点「重新扫描」即可接入".to_string()
                                                    } else {
                                                        format!("{msg}；装完后点「重新扫描」")
                                                    };
                                                    this.toast(notice, false, cx);
                                                }
                                                Err(err) => this.toast(err, true, cx),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }))
                            }),
                    ),
            )
            .into_any_element();
        let modal = ui::modal_shell(
            "install-modal",
            520.0,
            format!("安装 {}", env.name),
            "会打开一个终端窗口，按官方方式安装；装好后接着进入初次登录/配置。整个过程都在终端里，你能看到每一步。",
            frame.backdrop_alpha,
            self.services.modal_guard.clone(),
            self.motion.apply_modal_in("install-modal", div().child(body)).into_any_element(),
            cx.listener(|this, _, _, cx| {
                this.services.install_confirm_agent = None;
                this.motion.close_overlay("install-modal");
                cx.notify();
            }),
        );
        Some(modal.into_any_element())
    }

    fn render_companion_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.services.companion_modal.as_ref()?;
        self.motion.open_overlay("companion-modal", OverlayKind::Modal);
        let frame = self.motion.overlay_frame("companion-modal");
        let btn = self.btn;
        let name_text = d.name_input.read(cx).value().to_string();
        let fallback_letter = name_text.trim().chars().next().unwrap_or('伴').to_string();
        let comp_face = ui::face_of(d.avatar.as_deref(), &fallback_letter);
        let key_source = d.key_source.clone();
        let key_dropdown_open = d.key_dropdown_open;
        let guide_open = d.guide_open;
        let testing = d.testing;
        let saving = d.saving;
        let test_ok = d.test_ok;
        let test_msg = d.test_message.clone();
        let test_models = d.test_models.clone();
        let form_err = d.error.clone();

        let name_inp = d.name_input.clone();
        let sub_inp = d.subtitle_input.clone();
        let end_inp = d.endpoint_input.clone();
        let sec_inp = d.secret_input.clone();
        let env_inp = d.key_env_input.clone();
        let file_inp = d.key_file_input.clone();
        let kname_inp = d.key_name_input.clone();
        let model_inp = d.model_input.clone();
        let persona_inp = d.persona_input.clone();

        let body = div()
            .id("companion-modal-body-scroll")
            .max_h(px(540.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Some(m) = this.services.companion_modal.as_mut() {
                    if m.key_dropdown_open {
                        m.key_dropdown_open = false;
                        cx.notify();
                    }
                }
            }))
            // 怎么接入引导
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(rgba(0xffffff8c))
                    .border_1()
                    .border_color(rgba(0xffffffe6))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("comp-guide-toggle")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0x4b5373))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.services.companion_modal.as_mut() {
                                    m.guide_open = !m.guide_open;
                                    cx.notify();
                                }
                            }))
                            .child(if guide_open { "▾" } else { "▸" })
                            .child("怎么接入？"),
                    )
                    .when(guide_open, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(20.))
                                .text_color(rgb(0x55607d))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child("只要提供 OpenAI 兼容接口（/v1/models 和流式 /v1/chat/completions），就能接进来：")
                                .child("• 自建陪伴服务：填服务地址（如 http://127.0.0.1:8650），Key 按服务要求填，人设留空。")
                                .child("• 本机模型：Ollama 填 http://127.0.0.1:11434/v1，LM Studio 填 http://127.0.0.1:1234/v1，Key 选「不需要」。")
                                .child("• 云端模型：DeepSeek 填 https://api.deepseek.com，OpenAI 填 https://api.openai.com/v1；Key 可加密保存或读环境变量/.env。"),
                        )
                    }),
            )
            // 头像 + 名字/简介
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(
                        div()
                            .id("comp-avatar-pick")
                            .pt(px(18.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .tooltip(ui::hover_tip("点击更换陪伴头像"))
                            .on_click(cx.listener(|this, _, _, cx| this.upload_companion_avatar(cx)))
                            .child(ui::face(&comp_face, 64., 32., 1.5))
                            .child(div().text_size(px(11.)).text_color(rgb(0x7f86a3)).child("换头像")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("名字"))
                                    .child(Input::new(&name_inp).text_size(px(12.5))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("一句话介绍"))
                                    .child(Input::new(&sub_inp).text_size(px(12.5))),
                            ),
                    ),
            )
            // 接口地址
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("接口地址"))
                    .child(Input::new(&end_inp).text_size(px(12.5))),
            )
            // Key 来源（dropdown_overlay，G-051）
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("Key"))
                    .child(
                        div()
                            .id("comp-key-source-btn")
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(rgba(0xffffffd9))
                            .border_1()
                            .border_color(rgba(0xcdcde4cc))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.5))
                            .text_color(rgb(0x4b5373))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(m) = this.services.companion_modal.as_mut() {
                                    m.key_dropdown_open = !m.key_dropdown_open;
                                    cx.notify();
                                }
                            }))
                            .child(key_source_label(&key_source))
                            .child(div().text_color(rgba(ACCENT2)).child("⌄")),
                    )
                    .when(key_dropdown_open, |d| {
                        let opts = div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(["none", "inline", "env", "file"].into_iter().map(|ks| {
                                let selected = ks == key_source;
                                div()
                                    .id(SharedString::from(format!("cks-{ks}")))
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(6.))
                                    .text_size(px(12.))
                                    .when(selected, |d| d.bg(rgba(0xa598d82e)))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(rgba(0xa598d81f)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(m) = this.services.companion_modal.as_mut() {
                                            m.key_source = ks.to_string();
                                            m.key_dropdown_open = false;
                                            cx.notify();
                                        }
                                    }))
                                    .child(key_source_label(ks))
                            }));
                        d.child(ui::dropdown_overlay("comp-key-source-menu", 58.0, 260.0, 200.0, opts.into_any_element()))
                    }),
            )
            .when(key_source == "inline", |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("Key"))
                        .child(Input::new(&sec_inp).text_size(px(12.5))),
                )
            })
            .when(key_source == "env", |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("环境变量名"))
                        .child(Input::new(&env_inp).text_size(px(12.5))),
                )
            })
            .when(key_source == "file", |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child(".env 文件位置"))
                                .child(Input::new(&file_inp).text_size(px(12.5))),
                        )
                        .child(
                            div()
                                .w(px(180.))
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("变量名"))
                                .child(Input::new(&kname_inp).text_size(px(12.5))),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("模型（可选，留空用服务的第一个）"))
                    .child(Input::new(&model_inp).text_size(px(12.5)))
                    .when(!test_models.is_empty(), |d| {
                        // 全量显示候选模型（支持滚动，不再硬截 8 个，G-058）
                        d.child(
                            div()
                                .id("comp-models-scroll")
                                .max_h(px(120.))
                                .overflow_y_scroll()
                                .mt(px(4.))
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(test_models.into_iter().map(|m| {
                                    let minp = model_inp.clone();
                                    let m2 = m.clone();
                                    div()
                                        .id(SharedString::from(format!("comp-m-{m}")))
                                        .px(px(8.))
                                        .py(px(2.))
                                        .rounded_full()
                                        .bg(rgba(0xa598d824))
                                        .text_size(px(11.))
                                        .text_color(rgb(0x4b5373))
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgba(0xa598d840)))
                                        .on_click(cx.listener(move |_, _, window, cx| {
                                            minp.update(cx, |s, cx| s.set_value(m2.clone(), window, cx));
                                        }))
                                        .child(m)
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(11.5)).text_color(rgb(0x727c8b)).child("人设（可选，作为 system 消息发送）"))
                    .child(div().h(px(90.)).child(Textarea::new(&persona_inp).text_size(px(12.5)))),
            )
            .when(!test_msg.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(match test_ok {
                            Some(true) => rgb(0x4f8a6c),
                            Some(false) => rgb(0xad6659),
                            None => rgb(0x666d8c),
                        })
                        .child(test_msg),
                )
            })
            .when(!form_err.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(form_err))
            })
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        chip_btn("comp-test-btn", if testing { "测试中…" } else { "测试连接" }, testing)
                            .when(!testing, |d| d.on_click(cx.listener(|this, _, _, cx| this.test_companion_cmd(cx)))),
                    )
                    .child(
                        primary_button("comp-save-btn", btn, if saving { "保存中…" } else { "保存" }, saving)
                            .h(px(34.))
                            .rounded(px(8.))
                            .when(!saving, |d| d.on_click(cx.listener(|this, _, _, cx| this.save_companion_cmd(cx)))),
                    ),
            )
            .into_any_element();

        let modal = ui::modal_shell(
            "companion-modal",
            620.0,
            "配置陪伴",
            "每个人可以接入自己的情感陪伴。同席只当客户端：人格、记忆在你的服务里，或者写在下面的人设里。",
            frame.backdrop_alpha,
            self.services.modal_guard.clone(),
            self.motion.apply_modal_in("companion-modal", div().child(body)).into_any_element(),
            cx.listener(|this, _, _, cx| {
                this.services.companion_modal = None;
                this.motion.close_overlay("companion-modal");
                cx.notify();
            }),
        );
        Some(modal.into_any_element())
    }

    fn render_app_update_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.services.app_update_modal.as_ref()?;
        self.motion.open_overlay("app-update-modal", OverlayKind::Modal);
        let frame = self.motion.overlay_frame("app-update-modal");
        let btn = self.btn;
        let version = m.update.version.clone();
        let current = m.update.current.clone();
        let busy = m.busy;
        let error = m.error.clone();
        let notes = if m.update.notes.is_empty() {
            "这一版没有写更新说明。".into()
        } else {
            m.update.notes.clone()
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .id("app-update-notes")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(rgba(0xf6f5fccc))
                    .text_size(px(12.5))
                    .line_height(px(20.))
                    .text_color(rgb(0x4a526e))
                    .child(notes),
            )
            .when(!error.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(rgb(0xad6659)).child(error))
            })
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(0x7f86a3))
                            .child(format!("有成员在回复或{}的活没结束时不会更新", ld(&self.leader, true, true))),
                    )
                    .child(
                        primary_button("apply-app-update-btn", btn, if busy { "正在下载…" } else { "下载并重启" }, busy)
                            .h(px(34.))
                            .rounded(px(8.))
                            .when(!busy, |d| d.on_click(cx.listener(|this, _, _, cx| this.apply_app_update_cmd(cx)))),
                    ),
            )
            .into_any_element();
        let modal = ui::modal_shell(
            "app-update-modal",
            520.0,
            format!("更新到 v{version}"),
            format!("当前 v{current}。下载新版、核对校验值后替换并重启同席。"),
            frame.backdrop_alpha,
            self.services.modal_guard.clone(),
            self.motion.apply_modal_in("app-update-modal", div().child(body)).into_any_element(),
            cx.listener(|this, _, _, cx| {
                this.services.app_update_modal = None;
                this.motion.close_overlay("app-update-modal");
                cx.notify();
            }),
        );
        Some(modal.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{format_check_result, is_desktop_only_error, service_version_text, update_state_label};
    use crate::types::{AppUpdate, RemoteGatewayStatus, RuntimeSnapshot, ServiceCheckResult, ServiceInfo};

    #[test]
    fn service_version_and_update_labels_match_ts() {
        assert_eq!(service_version_text(None, None), "版本未检测");
        let snap = RuntimeSnapshot { version: Some("v1.2.3".into()), ..Default::default() };
        assert_eq!(service_version_text(None, Some(&snap)), "运行 v1.2.3 · 来源 handshake");
        let info = ServiceInfo {
            runtime_version: Some("0.9.1".into()),
            version_source: "manifest".into(),
            ..Default::default()
        };
        assert_eq!(service_version_text(Some(&info), Some(&snap)), "运行 v0.9.1 · 来源 manifest");
        assert_eq!(update_state_label("unchecked"), "未检测");
        assert_eq!(update_state_label("managed"), "同席管理的版本");
        assert_eq!(update_state_label("external"), "本机安装的版本");
        assert_eq!(update_state_label("maintenance"), "维护中");
        assert_eq!(update_state_label("custom_code"), "custom_code");
    }

    #[test]
    fn desktop_only_error_detection_matches_transport_messages() {
        assert!(is_desktop_only_error("「remote_gateway_status」是桌面专属功能，新桌面版还没做"));
        assert!(is_desktop_only_error("「export_diagnostics」是桌面专属功能，新桌面版还没做"));
        assert!(!is_desktop_only_error("连不上同席，请检查同席是否在运行"));
    }

    #[test]
    fn service_types_deserialize_from_backend_json() {
        let info: ServiceInfo = serde_json::from_str(
            r#"{"id":"dsh-win","name":"DSH","connection":"connected","executable":"C:\\dsh.cmd","runtime_version":"0.4.0","installed_version":"0.4.0","version_source":"manifest","busy":false,"update_state":"managed","verified":true}"#,
        )
        .unwrap();
        assert_eq!(info.id, "dsh-win");
        assert_eq!(info.verified, Some(true));

        let chk: ServiceCheckResult = serde_json::from_str(
            r#"{"service_id":"codex-win","checked_at":"1700000000000","runtime_version":"0.1.0","installed_version":"0.1.0","version_source":"manifest","note":"ok","latest_version":"0.2.0","update_available":true,"check_source":"npm-registry"}"#,
        )
        .unwrap();
        let saved = format_check_result("codex-win", &chk);
        assert_eq!(saved.badge, "发现新版本 v0.2.0");
        assert!(saved.detail.contains("发现新版本"));

        let gw: RemoteGatewayStatus = serde_json::from_str(
            r#"{"enabled":true,"running":true,"address":"100.64.0.1:17680","url":"http://100.64.0.1:17680/?token=abc","error":null}"#,
        )
        .unwrap();
        assert!(gw.enabled && gw.running);
        assert_eq!(gw.address.as_deref(), Some("100.64.0.1:17680"));

        let upd: AppUpdate = serde_json::from_str(
            r#"{"current":"0.1.0","version":"0.2.0","notes":"notes","url":"https://example.com","exe":"https://example.com/a.exe","manifest":"https://example.com/m.json"}"#,
        )
        .unwrap();
        assert_eq!(upd.version, "0.2.0");
    }

    #[test]
    fn auto_connect_and_companion_validation_match_ts() {
        use std::collections::HashMap;
        use super::{should_auto_connect_agent, validate_companion_fields};

        let mut picks = HashMap::new();
        assert!(should_auto_connect_agent("codex-win", true, false, &picks));
        assert!(!should_auto_connect_agent("opencode-win", true, false, &picks));
        assert!(!should_auto_connect_agent("antigravity-win", true, false, &picks));

        picks.insert("opencode-win".into(), true);
        picks.insert("codex-win".into(), false);
        assert!(should_auto_connect_agent("opencode-win", true, false, &picks));
        assert!(!should_auto_connect_agent("codex-win", true, false, &picks));
        assert!(!should_auto_connect_agent("opencode-win", true, true, &picks));

        assert!(validate_companion_fields("阿尔比恩", Some("WSL 服务"), "http://127.0.0.1:8650", None).is_ok());
        assert!(validate_companion_fields("", None, "http://127.0.0.1:8650", None).is_err());
        assert!(validate_companion_fields("陪伴", None, "", None).is_err());
        let long_name = "名".repeat(21);
        assert!(validate_companion_fields(&long_name, None, "http://127.0.0.1", None).is_err());

        // 自动接入闸门：AGENT_HUB_AUTOCONNECT=0 或 app_info.autoconnect=false 均必须阻断自动接入；
        // 但复选框展示值只反映用户偏好（与 AGENT_HUB_AUTOCONNECT=0 解耦，R2-5）。
        use super::{auto_connect_pref_enabled, should_auto_connect_boot};
        assert!(auto_connect_pref_enabled(None));
        assert!(auto_connect_pref_enabled(Some("1")));
        assert!(!auto_connect_pref_enabled(Some("0")));
        assert!(should_auto_connect_boot(Some(true), None, None));
        assert!(should_auto_connect_boot(None, None, Some("1")));
        assert!(!should_auto_connect_boot(Some(false), None, Some("1")));
        assert!(!should_auto_connect_boot(Some(true), Some("0"), Some("1")));
        assert!(!should_auto_connect_boot(None, Some("0"), None));
        assert!(!should_auto_connect_boot(Some(true), None, Some("0")));
    }
}
