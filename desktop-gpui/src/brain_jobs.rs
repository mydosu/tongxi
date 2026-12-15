//! Leader 任务页：project_brain_jobs.ts + main.ts 的 refreshBrainJobs / renderBrainJobs 一比一迁移。
//! 覆盖状态条、计划流程图、待机、项目往来、用量、项目总账、计划与任务书、进行中/排队中任务卡、已结束任务列表。

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use chrono::TimeZone;
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::json;

use crate::{
    data,
    inquiries::ld,
    md,
    motion::{MotionController, PULSE_MEMBER_MS},
    plan_graph::PlanGraphState,
    prefs,
    snapshot::base_agent,
    text::{Kind as TextKind, Paragraph, Span},
    transport::invoke,
    types::{BrainJob, BrainOverview, BrainWatch, JobUsage, LedgerRow, PlanDoc, ProjectRequest, UsageSum},
    ui::{self, header_button, page_header, text_button, ACCENT2, INK},
    Hub, Screen,
};

const RECENT: usize = 8;
/// .brain-job-text 的 max-height（styles.css:578，与 Tauri 一致）。
const TEXT_BOX_MAX_H: f32 = 420.0;
const OPEN_BLOCKS_KEY: &str = "hub.brain-blocks";

pub struct BrainJobsState {
    pub group: String,
    pub overview: Option<BrainOverview>,
    pub loading: bool,
    pub load_error: Option<String>,
    pub open_folds: HashSet<String>,
    pub armed: HashSet<String>,
    pub busy_actions: HashSet<String>,
    pub plan: PlanGraphState,
    pub scroll: ScrollHandle,
    pub text_scrolls: HashMap<String, ScrollHandle>,
    pub pending_jump: Rc<RefCell<Option<String>>>,
    pub flash_job: Option<String>,
    pub last_stamp: String,
    pub debounce_seq: u64,
    pub poll_started: bool,
}

impl Default for BrainJobsState {
    fn default() -> Self {
        let initial: Vec<String> = prefs::get(OPEN_BLOCKS_KEY)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| vec!["section|plan".to_string()]);
        Self {
            group: String::new(),
            overview: None,
            loading: false,
            load_error: None,
            open_folds: initial.into_iter().collect(),
            armed: HashSet::new(),
            busy_actions: HashSet::new(),
            plan: PlanGraphState::default(),
            scroll: ScrollHandle::new(),
            text_scrolls: HashMap::new(),
            pending_jump: Rc::new(RefCell::new(None)),
            flash_job: None,
            last_stamp: String::new(),
            debounce_seq: 0,
            poll_started: false,
        }
    }
}

impl BrainJobsState {
    pub fn is_open(&self, key: &str) -> bool {
        self.open_folds.contains(key)
    }

    pub fn is_rm_armed(&self, kind: &str, ids: &[String]) -> bool {
        self.armed.contains(&format!("rm:{kind}:{}", ids.join(",")))
    }

    pub fn persist_open_sections(&self) {
        let mut saved: Vec<&String> = self.open_folds.iter().filter(|k| k.starts_with("section|")).collect();
        saved.sort();
        if let Ok(json) = serde_json::to_string(&saved) {
            prefs::set(OPEN_BLOCKS_KEY, &json);
        }
    }

    pub fn open_fold_persist(&mut self, key: &str) {
        self.open_folds.insert(key.to_string());
        if key.starts_with("section|") {
            self.persist_open_sections();
        }
    }

    pub fn toggle_fold(&mut self, key: &str) {
        if !self.open_folds.remove(key) {
            self.open_folds.insert(key.to_string());
        }
        if key.starts_with("section|") {
            self.persist_open_sections();
        }
    }
}

pub fn center_scroll_y(item_top: f32, item_height: f32, viewport_height: f32, max_scroll: f32) -> f32 {
    (item_top + item_height * 0.5 - viewport_height * 0.5).clamp(0.0, max_scroll.max(0.0))
}

pub fn brain_jobs_stamp(ov: &BrainOverview, brain_busy: bool, now_ms: i64) -> String {
    let has_active_watch = ov.watches.iter().any(|w| w.status == "active");
    let has_live_job = ov.jobs.iter().any(job_live);
    let minute_bucket = if has_live_job || has_active_watch {
        now_ms.div_euclid(60_000)
    } else {
        0
    };
    let payload = serde_json::to_string(ov).unwrap_or_default();
    format!("{brain_busy}|{minute_bucket}|{payload}")
}

pub fn prune_armed(armed: &mut HashSet<String>, ov: &BrainOverview) {
    let live_jobs: HashSet<&str> = ov.jobs.iter().filter(|j| job_live(j)).map(|j| j.id.as_str()).collect();
    let all_jobs: HashSet<&str> = ov.jobs.iter().map(|j| j.id.as_str()).collect();
    let watches: HashSet<&str> = ov.watches.iter().map(|w| w.id.as_str()).collect();
    let plans: HashSet<&str> = ov.plans.iter().map(|p| p.file.as_str()).collect();
    let reqs: HashSet<&str> = ov.requests.iter().map(|r| r.id.as_str()).collect();
    armed.retain(|key| {
        if let Some(id) = key.strip_prefix("stop:") {
            live_jobs.contains(id)
        } else if let Some(id) = key.strip_prefix("cancel:") {
            reqs.contains(id)
        } else if let Some(rest) = key.strip_prefix("watch:") {
            rest.split_once(':').is_some_and(|(_, id)| watches.contains(id))
        } else if let Some(rest) = key.strip_prefix("rm:") {
            let Some((kind, ids)) = rest.split_once(':') else {
                return false;
            };
            !ids.is_empty()
                && ids.split(',').all(|id| match kind {
                    "jobs" => all_jobs.contains(id),
                    "watches" => watches.contains(id),
                    "docs" => plans.contains(id),
                    "requests" => reqs.contains(id),
                    _ => false,
                })
        } else {
            false
        }
    });
}

pub fn job_live(job: &BrainJob) -> bool {
    matches!(job.status.as_str(), "pending" | "running")
}

fn job_state_look(job: &BrainJob) -> (&'static str, &'static str, u32, u32) {
    // (label, tone, text_color, bg_color)
    match job.status.as_str() {
        "pending" => ("排队中", "pending", 0x6c86b6ff, 0x6c86b621),
        "running" => ("进行中", "running", 0x4a9f7bff, 0x4a9f7b21),
        "done" => ("已完成", "done", 0x7f74b4ff, 0xa598d829),
        _ if job.run_status.as_deref() == Some("interrupted") || job.error.as_deref() == Some("你在派活页取消了") => {
            ("已停止", "stopped", 0xb5873aff, 0xb5873a21)
        }
        _ => ("失败", "failed", 0xb0634fff, 0xb0634f1c),
    }
}

/// 「4 分钟」「2 小时 5 分」：一件活做了多久（project_brain_jobs.ts span）。
pub fn span(from_ms: i64, to_ms: i64) -> String {
    let minutes = ((to_ms - from_ms) as f64 / 60_000.0).round().max(0.0) as i64;
    if minutes < 1 {
        return "不到 1 分钟".into();
    }
    if minutes < 60 {
        return format!("{minutes} 分钟");
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if hours < 24 {
        if rest > 0 { format!("{hours} 小时 {rest} 分") } else { format!("{hours} 小时") }
    } else {
        format!("{} 天", (hours as f64 / 24.0).round() as i64)
    }
}

pub fn when(at_ms: i64) -> String {
    chrono::Local
        .timestamp_millis_opt(at_ms)
        .single()
        .map(|t| t.format("%-m月%-d日 %H:%M").to_string())
        .unwrap_or_default()
}

pub fn tokens(count: i64) -> String {
    if count < 10_000 {
        count.to_string()
    } else {
        format!("{:.1} 万", count as f64 / 10_000.0)
    }
}

fn usage_text(sum: &UsageSum) -> String {
    let fresh = (sum.input - sum.cache_read - sum.cache_write).max(0);
    format!(
        "新写入 {} · 缓存写 {} · 缓存读 {} · 输出 {}",
        tokens(fresh),
        tokens(sum.cache_write),
        tokens(sum.cache_read),
        tokens(sum.output)
    )
}

pub fn money(dollars: f64) -> String {
    if dollars < 0.01 { "<$0.01".into() } else { format!("${dollars:.2}") }
}

pub fn priced(cost: Option<f64>) -> String {
    match cost {
        None => "价格未知".into(),
        Some(c) => format!("≈ {}", money(c)),
    }
}

pub fn job_bill(usage: &JobUsage, leader: &str) -> String {
    let u = &usage.usage;
    let sum = UsageSum {
        turns: 1,
        input: u.input_tokens,
        cache_read: u.cached_read_tokens,
        cache_write: u.cached_write_tokens,
        output: u.output_tokens,
        cost: usage.cost,
    };
    let compare = match (usage.cost, usage.brain_cost) {
        (Some(c), Some(bc)) => {
            let saved = if bc > c { format!("，省 {}", money(bc - c)) } else { String::new() };
            format!("，{}做 ≈ {}{saved}", ld(leader, false, true), money(bc))
        }
        _ => String::new(),
    };
    format!("{} · {}{compare}", usage_text(&sum), priced(usage.cost))
}

/// DSH 的模型存成 JSON 数组（线路 + 模型），拆开显示。
pub fn model_text(model: Option<&str>) -> String {
    let Some(m) = model.filter(|s| !s.is_empty()) else {
        return "会话默认模型".into();
    };
    if let Ok(parts) = serde_json::from_str::<Vec<String>>(m) {
        return parts.join(" / ");
    }
    m.to_string()
}

fn job_title(job: &BrainJob) -> String {
    let first = job.content.trim().lines().next().unwrap_or("").trim();
    let stripped = first.strip_prefix("【所在步骤】").unwrap_or(first);
    stripped.chars().take(120).collect()
}

fn every_text(minutes: i64) -> String {
    let (count, unit) = if minutes % 1440 == 0 {
        (minutes / 1440, "天")
    } else if minutes % 60 == 0 {
        (minutes / 60, "小时")
    } else {
        (minutes, "分钟")
    };
    if count == 1 && unit != "分钟" {
        format!("每{unit}")
    } else {
        format!("每 {count} {unit}")
    }
}

/// 解析任务书勾选框 `- [ ]` / `- [x]`。
pub fn parse_plan_doc_steps(text: &str) -> (usize, usize, String) {
    let mut total = 0usize;
    let mut done = 0usize;
    let mut out = Vec::new();
    for line in text.lines() {
        let indent_len = line.len() - line.trim_start().len();
        let trimmed = &line[indent_len..];
        let mut replaced = None;
        let bullet_rest = trimmed
            .strip_prefix('-')
            .or_else(|| trimmed.strip_prefix('*'))
            .or_else(|| trimmed.strip_prefix('+'))
            .and_then(|after| {
                let rest = after.trim_start();
                (rest.len() < after.len()).then_some(rest)
            });
        if let Some(rest) = bullet_rest {
            if let Some(mark) = check_mark(rest) {
                total += 1;
                if mark != ' ' { done += 1; }
                let sym = if mark == ' ' { '☐' } else { '☑' };
                replaced = Some(format!("{}{} {sym}{}", &line[..indent_len], &trimmed[..1], &rest[3..]));
            }
        } else {
            let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 {
                if let Some(after_dot) = trimmed[digits..].strip_prefix('.') {
                    let rest = after_dot.trim_start();
                    if rest.len() < after_dot.len() {
                        if let Some(mark) = check_mark(rest) {
                            total += 1;
                            if mark != ' ' { done += 1; }
                            let sym = if mark == ' ' { '☐' } else { '☑' };
                            replaced = Some(format!("{}{} {sym}{}", &line[..indent_len], &trimmed[..digits + 1], &rest[3..]));
                        }
                    }
                }
            }
        }
        out.push(replaced.unwrap_or_else(|| line.to_string()));
    }
    (done, total, out.join("\n"))
}

fn check_mark(rest: &str) -> Option<char> {
    let b = rest.as_bytes();
    if b.len() >= 3 && b[0] == b'[' && matches!(b[1], b' ' | b'x' | b'X') && b[2] == b']' {
        Some(b[1] as char)
    } else {
        None
    }
}

fn state_pill(label: &str, fg: u32, bg: u32) -> Div {
    div()
        .flex_none()
        .px(px(9.))
        .py(px(1.))
        .rounded_full()
        .bg(rgba(bg))
        .text_size(px(11.5))
        .text_color(rgba(fg))
        .child(label.to_string())
}

pub fn section_block(
    motion: &MotionController,
    key: &'static str,
    title: &'static str,
    glance: String,
    open: bool,
    body: impl IntoElement,
    cx: &mut Context<Hub>,
) -> AnyElement {
    let key_owned = key.to_string();
    let grp = SharedString::from(format!("sec-grp-{key}"));
    div()
        .rounded(px(12.))
        .bg(rgba(0xffffff47))
        .px(px(18.))
        .py(px(12.))
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(format!("fold-{key}")))
                .group(grp.clone())
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.brain_jobs.toggle_fold(&key_owned);
                    if this.brain_jobs.is_open(&key_owned) {
                        this.motion.open_fold(&key_owned);
                    } else {
                        this.motion.close_fold(&key_owned);
                    }
                    cx.notify();
                }))
                .child(div().text_size(px(12.5)).text_color(rgb(0x7f86a3)).child(if open { "▾" } else { "▸" }))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(INK))
                        .group_hover(grp, |d| d.text_color(rgba(ACCENT2)))
                        .child(title),
                )
                .child(div().ml_auto().min_w_0().truncate().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(glance)),
        )
        .when(open, |d| d.child(motion.apply_fold_in(key, div().child(body))))
        .into_any_element()
}

impl Hub {
    fn ensure_brain_jobs_poll(&mut self, cx: &mut Context<Self>) {
        if self.brain_jobs.poll_started {
            return;
        }
        self.brain_jobs.poll_started = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(10)).await;
            let group = this
                .update(cx, |this, _| {
                    let on_page = this.screen == Screen::Chat
                        && this.detail.as_ref().is_some_and(|d| d.project.is_some())
                        && this.module.as_deref() == Some("brain-jobs");
                    on_page.then(|| this.selected.clone()).flatten()
                })
                .ok()
                .flatten();
            if let Some(group) = group {
                let _ = this.update(cx, |this, cx| this.refresh_brain_jobs(group, cx));
            }
        })
        .detach();
    }

    /// 刷新指定项目群的派活状态（main.ts refreshBrainJobs）。
    pub fn refresh_brain_jobs(&mut self, group_id: String, cx: &mut Context<Self>) {
        self.start_refresh_brain_jobs(group_id, true, cx);
    }

    fn start_refresh_brain_jobs(&mut self, group_id: String, notify_now: bool, cx: &mut Context<Self>) {
        let on_page = self.selected.as_deref() == Some(&group_id)
            && self.screen == Screen::Chat
            && self.detail.as_ref().is_some_and(|d| d.project.is_some())
            && self.module.as_deref() == Some("brain-jobs");

        if on_page && self.brain_jobs.group != group_id {
            self.brain_jobs.group = group_id.clone();
            self.brain_jobs.overview = None;
            self.brain_jobs.load_error = None;
            self.brain_jobs.loading = true;
            self.brain_jobs.last_stamp.clear();
            self.brain_jobs.text_scrolls.clear();
            *self.brain_jobs.pending_jump.borrow_mut() = None;
            self.brain_jobs.armed.clear();
            self.brain_jobs.plan.filter.clear();
            self.brain_jobs.plan.pick = None;
            self.brain_jobs.plan.show_history = None;
            self.brain_jobs.plan.history_open = false;
            self.hide_plan_tip();
            if notify_now {
                cx.notify();
            }
        }

        if on_page {
            let task = invoke::<BrainOverview>(cx, "brain_overview", json!({ "conversationId": group_id }));
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(overview) => {
                        let live = overview.jobs.iter().filter(|j| job_live(j)).count();
                        this.live_brain_jobs.insert(group_id.clone(), live);
                        if this.selected.as_deref() == Some(&group_id) {
                            this.brain_jobs.group = group_id;
                            this.brain_jobs.loading = false;
                            prune_armed(&mut this.brain_jobs.armed, &overview);
                            let brain_busy = overview
                                .chat
                                .as_deref()
                                .is_some_and(|c| data::busy_in(this.runtimes.get(base_agent(&overview.seat)), c));
                            let stamp = brain_jobs_stamp(&overview, brain_busy, chrono::Local::now().timestamp_millis());
                            let unchanged = this.brain_jobs.overview.is_some()
                                && this.brain_jobs.load_error.is_none()
                                && this.brain_jobs.last_stamp == stamp;
                            if unchanged {
                                return;
                            }
                            this.brain_jobs.last_stamp = stamp;
                            this.brain_jobs.load_error = None;
                            if let Some(show) = this.brain_jobs.plan.show_history {
                                if !overview.history.iter().any(|h| h.id == show) {
                                    this.brain_jobs.plan.show_history = None;
                                    this.brain_jobs.plan.filter.clear();
                                    this.brain_jobs.plan.pick = None;
                                }
                            }
                            this.brain_jobs.overview = Some(overview);
                            cx.notify();
                        }
                    }
                    Err(err) => {
                        this.live_brain_jobs.insert(group_id.clone(), 0);
                        if this.selected.as_deref() == Some(&group_id) && this.brain_jobs.group == group_id {
                            this.brain_jobs.loading = false;
                            if this.brain_jobs.overview.is_none() {
                                this.brain_jobs.load_error = Some(err);
                            }
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        } else {
            let task = invoke::<i64>(cx, "brain_live_jobs", json!({ "conversationId": group_id }));
            cx.spawn(async move |this, cx| {
                let live = task.await.unwrap_or(0).max(0) as usize;
                let _ = this.update(cx, |this, cx| {
                    let changed = this.live_brain_jobs.get(&group_id).copied().unwrap_or(0) != live;
                    this.live_brain_jobs.insert(group_id, live);
                    if changed {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub fn schedule_brain_jobs_refresh(&mut self, group_id: String, cx: &mut Context<Self>) {
        self.brain_jobs.debounce_seq = self.brain_jobs.debounce_seq.wrapping_add(1);
        let seq = self.brain_jobs.debounce_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| {
                if this.brain_jobs.debounce_seq == seq {
                    this.refresh_brain_jobs(group_id, cx);
                }
            });
        })
        .detach();
    }

    pub fn jump_to_job(&mut self, job_id: &str, cx: &mut Context<Self>) {
        let should_open_ended = self.brain_jobs.overview.as_ref().and_then(|overview| {
            let ended: Vec<&BrainJob> = overview.jobs.iter().filter(|j| !job_live(j) && !j.hidden).collect();
            ended.iter().position(|j| j.id == job_id).map(|pos| ended.len() > RECENT + 1 && pos >= RECENT)
        });
        if let Some(open_rest) = should_open_ended {
            self.brain_jobs.open_fold_persist("section|ended");
            if open_rest {
                self.brain_jobs.open_folds.insert("jobs|rest".into());
            }
            self.brain_jobs.open_folds.insert(format!("job|{job_id}"));
        }
        let jid = job_id.to_string();
        *self.brain_jobs.pending_jump.borrow_mut() = Some(jid.clone());
        self.motion.flash(&format!("job:{jid}"));
        self.brain_jobs.flash_job = Some(jid.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |this, cx| {
                if this.brain_jobs.flash_job.as_deref() == Some(&jid) {
                    this.brain_jobs.flash_job = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn job_jump_anchor(&self, job_id: &str) -> AnyElement {
        let jid = job_id.to_string();
        let scroll = self.brain_jobs.scroll.clone();
        let pending = self.brain_jobs.pending_jump.clone();
        canvas(
            move |bounds, window, _| {
                if pending.borrow().as_deref() == Some(jid.as_str()) {
                    let sb = scroll.bounds();
                    let vh = f32::from(sb.size.height);
                    if vh > 1.0 {
                        *pending.borrow_mut() = None;
                        let cur_y = f32::from(scroll.offset().y);
                        let unshifted_top = f32::from(bounds.origin.y - sb.origin.y) - cur_y;
                        let item_h = f32::from(bounds.size.height);
                        let max_y = f32::from(scroll.max_offset().y);
                        let target = center_scroll_y(unshifted_top, item_h, vh, max_y);
                        scroll.set_offset(point(px(0.), px(-target)));
                        window.request_animation_frame();
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn job_plain_text_box(&mut self, scroll_key: &str, content: &str, mono: bool, mt_6: bool) -> Stateful<Div> {
        let (size, lh, kind) = if mono {
            (12.0, 20.4, TextKind::Code)
        } else {
            (12.5, 21.25, TextKind::Plain)
        };
        let body = Paragraph::new(
            vec![Span { text: content.trim().to_string(), kind }],
            size,
            lh,
            rgb(0x4a526e).into(),
        )
        .into_any_element();
        self.job_text_box(scroll_key, body, mt_6)
    }

    fn job_md_text_box(&mut self, scroll_key: &str, content: &str, seq: u64, mt_6: bool) -> Stateful<Div> {
        let body = md::render(&md::parse(content.trim()), seq, 12.5, 21.25, rgb(0x4a526e).into()).into_any_element();
        self.job_text_box(scroll_key, body, mt_6)
    }

    fn job_text_box(&mut self, scroll_key: &str, body: AnyElement, mt_6: bool) -> Stateful<Div> {
        let handle = self
            .brain_jobs
            .text_scrolls
            .entry(scroll_key.to_string())
            .or_insert_with(ScrollHandle::new)
            .clone();
        // .brain-job-text（styles.css:578）：padding 11px 14px、圆角 10px、max-height 420px、超出在框内滚动。
        // 外层管圆角 / 底色 / 裁边，滚动交给内层：v4 审图 9 里正文直接排到了框外面，只挂 max_h + overflow_y_scroll 不够稳。
        div()
            .id(SharedString::from(format!("brain-job-text-{scroll_key}")))
            .when(mt_6, |d| d.mt(px(6.)))
            .flex_none()
            .rounded(px(10.))
            .bg(rgba(0xf6f5fccc))
            .max_h(px(TEXT_BOX_MAX_H))
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("brain-job-text-scroll-{scroll_key}")))
                    .flex_none()
                    .max_h(px(TEXT_BOX_MAX_H))
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .px(px(14.))
                    .py(px(11.))
                    .child(body),
            )
    }

    pub fn armed_remove_button(
        &self,
        group: &str,
        kind: &'static str,
        ids: Vec<String>,
        confirm: &str,
        label: &str,
        inline: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("rm:{kind}:{}", ids.join(","));
        let armed = self.brain_jobs.armed.contains(&key);
        let busy = self.brain_jobs.busy_actions.contains(&key);
        let text = if armed { confirm.to_string() } else { label.to_string() };
        let group_owned = group.to_string();
        let btn = div()
            .id(SharedString::from(format!("btn-{key}")))
            .px(px(if inline { 8. } else { 10. }))
            .py(px(3.))
            .rounded(px(8.))
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(if armed { rgb(0xb0634f) } else { rgb(0x666d8c) })
            .when(busy, |d| d.opacity(0.55))
            .when(!busy, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgba(0xffffff8c)).text_color(if armed { rgb(0xb0634f) } else { rgba(ACCENT2) }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.brain_jobs.armed.contains(&key) {
                            this.brain_jobs.armed.insert(key.clone());
                            cx.notify();
                            return;
                        }
                        this.brain_jobs.armed.remove(&key);
                        this.brain_jobs.busy_actions.insert(key.clone());
                        cx.notify();
                        let g = group_owned.clone();
                        let k = key.clone();
                        let task = invoke::<serde_json::Value>(cx, "remove_brain_items", json!({ "conversationId": g, "kind": kind, "ids": ids }));
                        cx.spawn(async move |this, cx| {
                            let res = task.await;
                            let _ = this.update(cx, |this, cx| {
                                this.brain_jobs.busy_actions.remove(&k);
                                match res {
                                    Ok(_) => {
                                        this.toast(if kind == "docs" { "已删除，原文件挪到项目的 .tongxi/已删除/" } else { "已删除" }, false, cx);
                                        this.refresh_brain_jobs(g, cx);
                                    }
                                    Err(e) => {
                                        this.toast(e, true, cx);
                                        cx.notify();
                                    }
                                }
                            });
                        })
                        .detach();
                    }))
            })
            .child(text);
        btn.into_any_element()
    }

    pub fn brain_jobs_page(&mut self, narrow: bool, project: String, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.ensure_brain_jobs_poll(cx);
        let group = self.selected.clone().unwrap_or_default();
        let leader = self.leader.clone();

        if self.brain_jobs.group != group && !group.is_empty() {
            self.start_refresh_brain_jobs(group.clone(), false, cx);
        }

        let overview = self.brain_jobs.overview.clone();
        let open_chat_btn = overview.as_ref().and_then(|ov| ov.chat.as_ref().map(|_| ov.seat.clone())).map(|seat| {
            let group_c = group.clone();
            header_button("open-brain-seat", format!("{}会话", ld(&leader, false, true)))
                .on_click(cx.listener(move |this, _, window, cx| this.select_module(group_c.clone(), seat.clone(), window, cx)))
        });

        // .chat-header h1 / p（theme.css:114-121、styles.css:145-146）：标题 17px 单行省略，副标题 12px、换行不截断。
        // ui::title_block 把副标题也 truncate 成单行省略（v4 审图 10），这里自己排一遍，副标题按可用宽度换行。
        let heading = div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .text_size(px(17.))
                    .line_height(px(25.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(INK))
                    .truncate()
                    .child(format!("{}任务", ld(&leader, false, true))),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(0x666d8c))
                    .child(format!("{project} · {}的计划与分配给成员的任务", ld(&leader, false, true))),
            );
        let header = page_header(
            narrow,
            heading,
            div()
                .flex()
                .gap(px(8.))
                .child(header_button("project-return-team", "团队对话").on_click({
                    let group = group.clone();
                    cx.listener(move |this, _, window, cx| this.select_module(group.clone(), "team".into(), window, cx))
                }))
                .children(open_chat_btn),
        );

        let pad_y = if narrow { 22. } else { 26. };
        let pad_x = if narrow { 22. } else { 32. };

        let body: AnyElement = match overview {
            None => {
                if let Some(err) = self.brain_jobs.load_error.clone() {
                    div().py(px(16.)).px(px(4.)).text_size(px(13.)).text_color(rgb(0xb0634f)).child(err).into_any_element()
                } else {
                    div()
                        .mx_auto()
                        .my(px(48.))
                        .px(px(16.))
                        .py(px(8.))
                        .rounded_full()
                        .bg(rgba(0xffffff8f))
                        .border_1()
                        .border_color(rgba(0xffffffc7))
                        .text_size(px(13.))
                        .text_color(rgb(0x666d8c))
                        .child("正在读取…")
                        .into_any_element()
                }
            }
            Some(ov) => self.render_brain_overview(&ov, &group, &leader, window, cx),
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .text_color(rgba(INK))
            .child(header)
            .child(
                div()
                    .id("brain-jobs-content")
                    .track_scroll(&self.brain_jobs.scroll)
                    .on_scroll(cx.listener(|this, _, _, cx| {
                        if this.hide_plan_tip() {
                            cx.notify();
                        }
                    }))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(pad_x))
                    .py(px(pad_y))
                    .child(div().w_full().max_w(px(880.)).mx_auto().flex().flex_col().gap(px(12.)).child(body)),
            )
    }

    fn render_brain_overview(&mut self, ov: &BrainOverview, group: &str, leader: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let brain_busy = ov
            .chat
            .as_deref()
            .is_some_and(|c| data::busy_in(self.runtimes.get(base_agent(&ov.seat)), c));
        if brain_busy {
            window.request_animation_frame();
        }
        let dot_pulse = if brain_busy {
            self.motion.pulse_01(PULSE_MEMBER_MS)
        } else {
            0.0
        };
        let dot_ring_alpha = if brain_busy {
            (28.0 + 46.0 * dot_pulse).round() as u32
        } else {
            0x40
        };
        let dot_ring_color = if brain_busy {
            (0x4a9f7b << 8) | dot_ring_alpha
        } else {
            0xc6c9d840
        };
        let dot_ring_spread = if brain_busy { 2.0 + 3.0 * dot_pulse } else { 3.0 };

        let live: Vec<&BrainJob> = ov.jobs.iter().filter(|j| job_live(j)).collect();
        let ended: Vec<&BrainJob> = ov.jobs.iter().filter(|j| !job_live(j) && !j.hidden).collect();

        // 状态行
        let status_summary = format!(
            "{}{}",
            if live.is_empty() { "暂无进行中的任务".into() } else { format!("{} 项任务进行中", live.len()) },
            if ov.waiting > 0 {
                format!(" · {} 条结果或回答待送达{}", ov.waiting, ld(leader, true, false))
            } else {
                String::new()
            }
        );
        let status_bar = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(4.))
            .pt(px(4.))
            .pb(px(6.))
            .child(
                div()
                    .size(px(9.))
                    .rounded_full()
                    .bg(if brain_busy { rgb(0x4a9f7b) } else { rgb(0xc6c9d8) })
                    .shadow(vec![ui::ring(rgba(dot_ring_color).into(), dot_ring_spread)]),
            )
            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(format!(
                "{}{}",
                ld(leader, false, true),
                if brain_busy { "正在回复" } else { "空闲" }
            )))
            .child(div().text_size(px(12.5)).text_color(rgb(0x666d8c)).child(status_summary));

        let plan_el = self.render_plan_section(ov, group, window, cx);
        let watches_el = self.watches_section(&ov.watches, group, leader, cx);
        let requests_el = self.requests_section(&ov.requests, group, leader, cx);
        let usage_el = self.usage_section(ov, leader, cx);
        let ledger_el = self.ledger_section(&ov.ledger, cx);
        let docs_el = self.plans_section(&ov.plans, group, leader, cx);

        let live_cards: Vec<AnyElement> = if !live.is_empty() {
            live.iter().map(|job| self.live_job_card(job, group, leader, window, cx)).collect()
        } else if ended.is_empty() {
            vec![div()
                .my(px(4.))
                .py(px(22.))
                .px(px(4.))
                .text_size(px(13.))
                .line_height(px(23.4))
                .text_color(rgb(0x666d8c))
                .child(format!(
                    "{}尚未分配任务。在团队对话中提出需求后，{}会将任务分配给成员，已分配的任务列在此处。",
                    ld(leader, false, true),
                    ld(leader, false, true)
                ))
                .into_any_element()]
        } else {
            Vec::new()
        };

        let ended_el = (!ended.is_empty()).then(|| self.ended_jobs_section(&ended, group, leader, window, cx));

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(status_bar)
            .child(plan_el)
            .children(watches_el)
            .children(requests_el)
            .child(usage_el)
            .children(ledger_el)
            .child(docs_el)
            .children(live_cards)
            .children(ended_el)
            .into_any_element()
    }

    fn fold_row(
        &mut self,
        key: String,
        summary_content: AnyElement,
        body: AnyElement,
        group: &str,
        remove_kind: &'static str,
        remove_ids: Vec<String>,
        confirm: &str,
        remove_label: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.brain_jobs.is_open(&key);
        let key_click = key.clone();
        let grp = SharedString::from(format!("fold-grp-{key}"));
        let rm_btn = self.armed_remove_button(group, remove_kind, remove_ids, confirm, remove_label, true, cx);

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id(SharedString::from(format!("row-fold-{key}")))
                            .group(grp)
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .py(px(4.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.brain_jobs.toggle_fold(&key_click);
                                if this.brain_jobs.is_open(&key_click) {
                                    this.motion.open_fold(&key_click);
                                } else {
                                    this.motion.close_fold(&key_click);
                                }
                                cx.notify();
                            }))
                            .child(div().flex_none().text_size(px(12.5)).text_color(rgb(0x7f86a3)).child(if open { "▾" } else { "▸" }))
                            .child(summary_content),
                    )
                    .child(rm_btn),
            )
            .when(open, |d| d.child(self.motion.apply_fold_in(&key, div().pl(px(18.)).pt(px(6.)).child(body))))
            .into_any_element()
    }

    fn fold_rest<T: Clone>(
        &mut self,
        items: &[&T],
        keep: usize,
        remove_kind: &'static str,
        rest_title_tmpl: &str,
        rest_confirm_tmpl: &str,
        id_of: impl Fn(&T) -> String,
        mut render_row: impl FnMut(&mut Self, &T, &mut Context<Self>) -> AnyElement,
        group: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let rest = if items.len() > keep + 1 { &items[keep..] } else { &[] };
        let head = &items[..items.len() - rest.len()];
        let mut out: Vec<AnyElement> = head.iter().map(|item| render_row(self, item, cx)).collect();
        if !rest.is_empty() {
            let n_str = rest.len().to_string();
            let title = rest_title_tmpl.replace('#', &n_str);
            let confirm = rest_confirm_tmpl.replace('#', &n_str);
            let ids: Vec<String> = rest.iter().map(|item| id_of(item)).collect();
            let rest_key = format!("{remove_kind}|rest");
            let rest_open = self.brain_jobs.is_open(&rest_key);
            let rest_grp = SharedString::from(format!("fold-grp-{rest_key}"));
            let body = if rest_open {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(rest.iter().map(|item| render_row(self, item, cx)))
                    .into_any_element()
            } else {
                div().into_any_element()
            };
            out.push(self.fold_row(
                rest_key,
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(INK))
                    .group_hover(rest_grp, |d| d.text_color(rgba(ACCENT2)))
                    .child(title)
                    .into_any_element(),
                body,
                group,
                remove_kind,
                ids,
                &confirm,
                "全部删除",
                cx,
            ));
        }
        out
    }

    fn watches_section(&mut self, watches: &[BrainWatch], group: &str, leader: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        if watches.is_empty() {
            return None;
        }
        let active: Vec<&BrainWatch> = watches.iter().filter(|w| w.status == "active").collect();
        let paused: Vec<&BrainWatch> = watches.iter().filter(|w| w.status == "paused").collect();
        let over: Vec<&BrainWatch> = watches.iter().filter(|w| w.status == "done").collect();

        let mut parts = Vec::new();
        if !active.is_empty() { parts.push(format!("待机中 {}", active.len())); }
        if !paused.is_empty() { parts.push(format!("已暂停 {}", paused.len())); }
        if !over.is_empty() { parts.push(format!("已结束 {}", over.len())); }
        if let Some(min_next) = active.iter().map(|w| w.next_at).min() {
            parts.push(format!("下次 {}", when(min_next)));
        }
        let glance = parts.join(" · ");
        let open = self.brain_jobs.is_open("section|watches");

        let body = if !open {
            div().into_any_element()
        } else {
            let live_cards: Vec<AnyElement> = active
                .into_iter()
                .chain(paused)
                .enumerate()
                .map(|(idx, w)| self.watch_card(w, idx > 0, group, leader, cx))
                .collect();
            let over_rows = self.fold_rest(
                &over,
                0,
                "watches",
                "已结束的 # 个",
                "确认删除这 # 个？",
                |w| w.id.clone(),
                |this, w, cx| this.watch_done_row(w, group, leader, cx),
                group,
                cx,
            );
            div()
                .pt(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(12.)).text_color(rgb(0x7f86a3)).child(format!(
                    "{}挂的定时提醒和状态监控：到点由同席叫醒，不用一直开着等。同席关着时不跑，开了以后补一次。",
                    ld(leader, false, true)
                )))
                .children(live_cards)
                .children(over_rows)
                .into_any_element()
        };

        Some(section_block(&self.motion, "section|watches", "待机", glance, open, body, cx))
    }

    fn watch_meta_line(&self, w: &BrainWatch, leader: &str) -> Div {
        let cadence = match (w.every_minutes, w.check_cmd.as_ref()) {
            (Some(m), Some(_)) => format!("{}看一次有没有变化", every_text(m)),
            (Some(m), None) => every_text(m),
            (None, _) => "只一次".into(),
        };
        let until = w.until_at.map(|u| format!("，到 {} 为止", when(u))).unwrap_or_default();
        let assignee = match &w.member_name {
            Some(m) => format!("交给 {m} 去看"),
            None => format!("到点叫醒{}", ld(leader, true, false)),
        };
        let last = w.last_result.as_ref().map(|r| {
            let prefix = w.last_at.map(|a| format!("{}：", when(a))).unwrap_or_default();
            format!("{prefix}{r}")
        });
        div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .text_size(px(11.5))
            .text_color(rgb(0x7f86a3))
            .child(format!("{cadence}{until}"))
            .child(assignee)
            .child(format!("已触发 {} 次", w.fired))
            .when_some(last, |d, l| d.child(l))
    }

    fn watch_card(&mut self, w: &BrainWatch, border_top: bool, group: &str, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let title: String = w.note.trim().lines().next().unwrap_or("").chars().take(80).collect();
        let (label, fg, bg) = if w.status == "active" {
            ("待机中", 0x4a9f7bff, 0x4a9f7b21)
        } else {
            ("已暂停", 0xb5873aff, 0xb5873a21)
        };
        let next = if w.status == "active" {
            format!("下次 {}", when(w.next_at))
        } else {
            w.last_at.map(|a| format!("上次 {}", when(a))).unwrap_or_default()
        };
        let has_detail = w.note.trim() != title || w.check_cmd.is_some();
        let fold_key = format!("watch|{}", w.id);
        let detail_open = self.brain_jobs.is_open(&fold_key);

        let watch_btn = |action: &'static str, text: &'static str, is_text: bool, cx: &mut Context<Self>| -> AnyElement {
            let key = format!("watch:{}:{}", action, w.id);
            let armed = action == "remove" && self.brain_jobs.armed.contains(&key);
            let busy = self.brain_jobs.busy_actions.contains(&key);
            let wid = w.id.clone();
            let g = group.to_string();
            let display = if armed { "确认删除？" } else { text };
            div()
                .id(SharedString::from(format!("btn-{key}")))
                .px(px(if is_text { 8. } else { 14. }))
                .py(px(if is_text { 3. } else { 6. }))
                .rounded(px(8.))
                .text_size(px(12.))
                .text_color(if armed { rgb(0xb0634f) } else if is_text { rgb(0x666d8c) } else { rgb(0x4b5373) })
                .when(busy, |d| d.opacity(0.55))
                .when(!busy, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(rgba(0xffffff8c)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if action == "remove" && !this.brain_jobs.armed.contains(&key) {
                                this.brain_jobs.armed.insert(key.clone());
                                cx.notify();
                                return;
                            }
                            this.brain_jobs.armed.remove(&key);
                            this.brain_jobs.busy_actions.insert(key.clone());
                            cx.notify();
                            let g2 = g.clone();
                            let k2 = key.clone();
                            let task = invoke::<serde_json::Value>(cx, "brain_watch_action", json!({ "conversationId": g, "watchId": wid, "action": action }));
                            cx.spawn(async move |this, cx| {
                                let res = task.await;
                                let _ = this.update(cx, |this, cx| {
                                    this.brain_jobs.busy_actions.remove(&k2);
                                    match res {
                                        Ok(_) => {
                                            let msg = match action {
                                                "pause" => "已暂停",
                                                "resume" => "已恢复",
                                                "run" => "马上跑一次",
                                                _ => "已删除",
                                            };
                                            this.toast(msg, false, cx);
                                            this.refresh_brain_jobs(g2, cx);
                                        }
                                        Err(e) => {
                                            this.toast(e, true, cx);
                                            cx.notify();
                                        }
                                    }
                                });
                            })
                            .detach();
                        }))
                })
                .child(display)
                .into_any_element()
        };

        let (pause_or_resume, pause_text) = if w.status == "active" { ("pause", "暂停") } else { ("resume", "继续") };
        let b1 = watch_btn(pause_or_resume, pause_text, false, cx);
        let b2 = watch_btn("run", "现在跑一次", false, cx);
        let b3 = watch_btn("remove", "删除", true, cx);

        let key_click = fold_key.clone();
        let detail_grp = SharedString::from(format!("w-grp-{}", w.id));
        let detail_boxes = detail_open.then(|| {
            let note_key = format!("watch:{}:note", w.id);
            let note_box = self.job_plain_text_box(&note_key, &w.note, false, false);
            let cmd_box = w.check_cmd.as_ref().map(|cmd| {
                let cmd_key = format!("watch:{}:cmd", w.id);
                self.job_plain_text_box(&cmd_key, cmd, true, false)
            });
            self.motion.apply_fold_in(
                &fold_key,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("要做的事"))
                    .child(note_box)
                    .when_some(cmd_box, |d, cb| {
                        d.child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("每次跑的命令（输出变了才叫醒）"))
                            .child(cb)
                    }),
            )
        });
        div()
            .when(border_top, |d| d.border_t_1().border_color(rgba(0xcdcde473)).pt(px(10.)))
            .when(!border_top, |d| d.pt(px(2.)))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(div().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(title))
                    .child(state_pill(label, fg, bg))
                    .child(div().ml_auto().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(next)),
            )
            .child(self.watch_meta_line(w, leader))
            .when(has_detail, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .id(SharedString::from(format!("w-fold-{}", w.id)))
                                .group(detail_grp.clone())
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.5))
                                .text_color(rgb(0x666d8c))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.brain_jobs.toggle_fold(&key_click);
                                    if this.brain_jobs.is_open(&key_click) {
                                        this.motion.open_fold(&key_click);
                                    } else {
                                        this.motion.close_fold(&key_click);
                                    }
                                    cx.notify();
                                }))
                                .child(div().text_color(rgb(0x7f86a3)).child(if detail_open { "▾" } else { "▸" }))
                                .child(div().group_hover(detail_grp, |d| d.text_color(rgba(ACCENT2))).child("详情")),
                        )
                        .children(detail_boxes),
                )
            })
            .child(div().flex().items_center().gap(px(12.)).pt(px(2.)).child(b1).child(b2).child(b3))
            .into_any_element()
    }

    fn watch_done_row(&mut self, w: &BrainWatch, group: &str, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let title: String = w.note.trim().lines().next().unwrap_or("").chars().take(80).collect();
        let key = format!("watch|{}", w.id);
        let open = self.brain_jobs.is_open(&key);
        let rm_armed = self.brain_jobs.is_rm_armed("watches", std::slice::from_ref(&w.id));
        let grp = SharedString::from(format!("fold-grp-{key}"));
        let summary = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(INK))
                    .group_hover(grp, |d| d.text_color(rgba(ACCENT2)))
                    .child(title),
            )
            .when(!rm_armed, |d| {
                d.child(state_pill("已结束", 0x7f74b4ff, 0xa598d829))
                    .child(div().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(w.last_at.map(|a| format!("上次 {}", when(a))).unwrap_or_default()))
            })
            .into_any_element();

        let body = if open {
            let note_box = self.job_plain_text_box(&format!("watch-done:{}:note", w.id), &w.note, false, false);
            let cmd_box = w.check_cmd.as_ref().map(|cmd| {
                self.job_plain_text_box(&format!("watch-done:{}:cmd", w.id), cmd, true, false)
            });
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(self.watch_meta_line(w, leader))
                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("要做的事"))
                .child(note_box)
                .when_some(cmd_box, |d, cb| {
                    d.child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("每次跑的命令（输出变了才叫醒）"))
                        .child(cb)
                })
                .into_any_element()
        } else {
            div().into_any_element()
        };

        self.fold_row(key, summary, body, group, "watches", vec![w.id.clone()], "确认删除？", "删除", cx)
    }

    fn requests_section(&mut self, requests: &[ProjectRequest], group: &str, leader: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        if requests.is_empty() {
            return None;
        }
        let live: Vec<&ProjectRequest> = requests.iter().filter(|r| matches!(r.status.as_str(), "approving" | "open")).collect();
        let ended: Vec<&ProjectRequest> = requests.iter().filter(|r| !matches!(r.status.as_str(), "approving" | "open")).collect();

        let mut parts = Vec::new();
        if !live.is_empty() { parts.push(format!("进行中 {}", live.len())); }
        if !ended.is_empty() { parts.push(format!("已结束 {}", ended.len())); }
        let glance = parts.join(" · ");
        let open = self.brain_jobs.is_open("section|requests");

        let body = if !open {
            div().into_any_element()
        } else {
            let live_cards: Vec<AnyElement> = live.iter().enumerate().map(|(i, r)| self.request_card(r, i > 0, group, leader, cx)).collect();
            let ended_rows = self.fold_rest(
                &ended,
                0,
                "requests",
                "已结束的 # 件",
                "两边一起删这 # 件，确认？",
                |r| r.id.clone(),
                |this, r, cx| this.request_ended_row(r, group, cx),
                group,
                cx,
            );
            div().pt(px(10.)).flex().flex_col().gap(px(8.)).children(live_cards).children(ended_rows).into_any_element()
        };

        Some(section_block(&self.motion, "section|requests", "项目往来", glance, open, body, cx))
    }

    fn request_state_look(status: &str) -> (&'static str, u32, u32) {
        match status {
            "approving" => ("等用户点头", 0x6c86b6ff, 0x6c86b621),
            "open" => ("进行中", 0x4a9f7bff, 0x4a9f7b21),
            "done" => ("已交回", 0x7f74b4ff, 0xa598d829),
            "declined" => ("没接", 0xb0634fff, 0xb0634f1c),
            _ => ("已撤销", 0xb5873aff, 0xb5873a21),
        }
    }

    fn request_card(&mut self, item: &ProjectRequest, border_top: bool, group: &str, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let (label, fg, bg) = Self::request_state_look(&item.status);
        let who = if item.direction == "out" {
            format!("请「{}」做", item.project)
        } else {
            format!("「{}」请本项目做", item.project)
        };
        let title: String = item.content.trim().lines().next().unwrap_or("").chars().take(100).collect();
        let wait = if item.status == "approving" {
            if item.direction == "in" { "（到协作问答里决定接不接）" } else { "（等对方的用户决定接不接）" }
        } else {
            ""
        };
        let key = format!("request|{}", item.id);
        let detail_open = self.brain_jobs.is_open(&key);
        let seq = item.id.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));

        let cancel_key = format!("cancel:{}", item.id);
        let armed = self.brain_jobs.armed.contains(&cancel_key);
        let busy = self.brain_jobs.busy_actions.contains(&cancel_key);
        let req_id = item.id.clone();
        let g = group.to_string();
        let leader_msg = format!("已停掉，两边的{}都会收到说明", ld(leader, true, true));

        let key_click = key.clone();
        let req_grp = SharedString::from(format!("req-grp-{}", item.id));
        let detail_boxes = detail_open.then(|| {
            let content_box = self.job_md_text_box(&format!("req:{}:content", item.id), &item.content, seq, false);
            let last_box = item.last.as_ref().map(|last| {
                self.job_md_text_box(&format!("req:{}:last", item.id), last, seq.wrapping_add(1), false)
            });
            self.motion.apply_fold_in(
                &key,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("需求"))
                    .child(content_box)
                    .when_some(last_box, |d, lb| {
                        d.child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("最近一条"))
                            .child(lb)
                    }),
            )
        });
        div()
            .when(border_top, |d| d.border_t_1().border_color(rgba(0xcdcde473)).pt(px(10.)))
            .when(!border_top, |d| d.pt(px(2.)))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(div().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(who))
                    .child(state_pill(label, fg, bg))
                    .child(div().ml_auto().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(when(item.updated_at))),
            )
            .child(div().text_size(px(14.)).line_height(px(23.)).text_color(rgba(INK)).child(format!("{title}{wait}")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(SharedString::from(format!("req-fold-{}", item.id)))
                            .group(req_grp.clone())
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.5))
                            .text_color(rgb(0x666d8c))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.brain_jobs.toggle_fold(&key_click);
                                if this.brain_jobs.is_open(&key_click) {
                                    this.motion.open_fold(&key_click);
                                } else {
                                    this.motion.close_fold(&key_click);
                                }
                                cx.notify();
                            }))
                            .child(div().text_color(rgb(0x7f86a3)).child(if detail_open { "▾" } else { "▸" }))
                            .child(div().group_hover(req_grp, |d| d.text_color(rgba(ACCENT2))).child("往来内容")),
                    )
                    .children(detail_boxes),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(16.))
                    .text_size(px(11.5))
                    .text_color(rgb(0x7f86a3))
                    .child(format!("需求 {}", item.id.chars().take(8).collect::<String>()))
                    .child(format!("来回 {} 次", item.rounds)),
            )
            .child(
                div().pt(px(2.)).flex().child(
                    div()
                        .id(SharedString::from(format!("btn-{cancel_key}")))
                        .px(px(14.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .text_size(px(12.))
                        .when(armed, |d| d.bg(rgba(0xfff6f3cc)).border_1().border_color(rgba(0xb0634f59)).text_color(rgb(0xb0634f)))
                        .when(!armed, |d| d.text_color(rgb(0x4b5373)))
                        .when(busy, |d| d.opacity(0.55))
                        .when(!busy, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(if armed { rgba(0xfff6f3ff) } else { rgba(0xffffff8c) }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.brain_jobs.armed.contains(&cancel_key) {
                                        this.brain_jobs.armed.insert(cancel_key.clone());
                                        cx.notify();
                                        return;
                                    }
                                    this.brain_jobs.armed.remove(&cancel_key);
                                    this.brain_jobs.busy_actions.insert(cancel_key.clone());
                                    cx.notify();
                                    let g2 = g.clone();
                                    let k2 = cancel_key.clone();
                                    let msg = leader_msg.clone();
                                    let task = invoke::<serde_json::Value>(cx, "cancel_project_request", json!({ "conversationId": g, "requestId": req_id }));
                                    cx.spawn(async move |this, cx| {
                                        let res = task.await;
                                        let _ = this.update(cx, |this, cx| {
                                            this.brain_jobs.busy_actions.remove(&k2);
                                            match res {
                                                Ok(_) => {
                                                    this.toast(msg, false, cx);
                                                    this.refresh_brain_jobs(g2, cx);
                                                }
                                                Err(e) => {
                                                    this.toast(e, true, cx);
                                                    cx.notify();
                                                }
                                            }
                                        });
                                    })
                                    .detach();
                                }))
                        })
                        .child(if armed { "确认停掉？" } else { "停掉这件" }),
                ),
            )
            .into_any_element()
    }

    fn request_ended_row(&mut self, item: &ProjectRequest, group: &str, cx: &mut Context<Self>) -> AnyElement {
        let (label, fg, bg) = Self::request_state_look(&item.status);
        let who = if item.direction == "out" {
            format!("请「{}」做", item.project)
        } else {
            format!("「{}」请本项目做", item.project)
        };
        let title: String = item.content.trim().lines().next().unwrap_or("").chars().take(100).collect();
        let key = format!("request|{}", item.id);
        let open = self.brain_jobs.is_open(&key);
        let seq = item.id.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));

        let rm_armed = self.brain_jobs.is_rm_armed("requests", std::slice::from_ref(&item.id));
        let grp = SharedString::from(format!("fold-grp-{key}"));

        let summary = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(INK))
                    .group_hover(grp, |d| d.text_color(rgba(ACCENT2)))
                    .child(format!("{who}：{title}")),
            )
            .when(!rm_armed, |d| {
                d.child(state_pill(label, fg, bg))
                    .child(div().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(when(item.updated_at)))
            })
            .into_any_element();

        let body = if open {
            let content_box = self.job_md_text_box(&format!("req-ended:{}:content", item.id), &item.content, seq, false);
            let last_box = item.last.as_ref().map(|last| {
                self.job_md_text_box(&format!("req-ended:{}:last", item.id), last, seq.wrapping_add(1), false)
            });
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(16.))
                        .text_size(px(11.5))
                        .text_color(rgb(0x7f86a3))
                        .child(format!("需求 {}", item.id.chars().take(8).collect::<String>()))
                        .child(format!("来回 {} 次", item.rounds)),
                )
                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("需求"))
                .child(content_box)
                .when_some(last_box, |d, lb| {
                    d.child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("最近一条"))
                        .child(lb)
                })
                .into_any_element()
        } else {
            div().into_any_element()
        };

        self.fold_row(key, summary, body, group, "requests", vec![item.id.clone()], "两边一起删，确认？", "删除", cx)
    }

    fn usage_section(&self, ov: &BrainOverview, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let glance_item = |label: &str, sum: &UsageSum| {
            format!("{label} {}", if sum.turns > 0 { priced(sum.cost) } else { "暂无".into() })
        };
        let glance = format!(
            "{} · {}",
            glance_item(&format!("{}今日", ld(leader, false, true)), &ov.usage.brain_today),
            glance_item("累计", &ov.usage.brain_total)
        );
        let open = self.brain_jobs.is_open("section|usage");

        let row = |label: String, text: String| {
            div()
                .flex()
                .gap(px(10.))
                .text_size(px(12.))
                .text_color(rgb(0x666d8c))
                .child(div().min_w(px(70.)).font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child(label))
                .child(div().flex_1().min_w_0().child(text))
        };
        let sum_line = |sum: &UsageSum| {
            if sum.turns > 0 {
                format!("{} 回合 · {} · {}", sum.turns, usage_text(sum), priced(sum.cost))
            } else {
                "暂无记录".into()
            }
        };

        let body = if !open {
            div().into_any_element()
        } else {
            let both: Vec<&JobUsage> = ov
                .jobs
                .iter()
                .filter_map(|j| j.usage.as_ref())
                .filter(|u| u.cost.is_some() && u.brain_cost.is_some())
                .collect();
            let members_row = (!both.is_empty()).then(|| {
                let spent: f64 = both.iter().filter_map(|u| u.cost).sum();
                let brain: f64 = both.iter().filter_map(|u| u.brain_cost).sum();
                let saved = if brain > spent { format!("，分活省了 {}", money(brain - spent)) } else { String::new() };
                row(
                    "成员累计".into(),
                    format!("{} 件活 ≈ {}，全交给{}的模型 ≈ {}{saved}（按 API 价折算）", both.len(), money(spent), ld(leader, true, true), money(brain)),
                )
            });

            div()
                .pt(px(10.))
                .pl(px(18.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(row(format!("{}今日", ld(leader, false, true)), sum_line(&ov.usage.brain_today)))
                .child(row(format!("{}累计", ld(leader, false, true)), sum_line(&ov.usage.brain_total)))
                .children(members_row)
                .when_some(ov.usage.context.filter(|&c| c > 0), |d, ctx| {
                    d.child(row(format!("{}上下文", ld(leader, false, true)), format!("{}（截至最近一回合结束）", tokens(ctx))))
                })
                .into_any_element()
        };

        section_block(&self.motion, "section|usage", "用量", glance, open, body, cx)
    }

    fn ledger_section(&self, rows: &[LedgerRow], cx: &mut Context<Self>) -> Option<AnyElement> {
        if rows.is_empty() {
            return None;
        }
        let total: f64 = rows.iter().map(|r| r.cost).sum();
        let glance = format!("累计 ≈ {}（按 API 价折算）", money(total));
        let open = self.brain_jobs.is_open("section|ledger");

        let body = if !open {
            div().into_any_element()
        } else {
            let group_rows = |title: &'static str, by_day: bool, key_fn: fn(&LedgerRow) -> String| {
                let mut order: Vec<String> = Vec::new();
                let mut sums: HashMap<String, LedgerRow> = HashMap::new();
                for r in rows {
                    let k = key_fn(r);
                    let entry = sums.entry(k.clone()).or_insert_with(|| {
                        order.push(k.clone());
                        LedgerRow { day: r.day.clone(), name: r.name.clone(), model: r.model.clone(), turns: 0, input: 0, output: 0, cost: 0.0, priced: 0 }
                    });
                    entry.turns += r.turns;
                    entry.input += r.input;
                    entry.output += r.output;
                    entry.cost += r.cost;
                    entry.priced += r.priced;
                }
                let mut list: Vec<(String, LedgerRow)> = order.into_iter().filter_map(|k| sums.remove(&k).map(|v| (k, v))).collect();
                if by_day {
                    list.truncate(14);
                } else {
                    list.sort_by(|a, b| b.1.cost.partial_cmp(&a.1.cost).unwrap_or(std::cmp::Ordering::Equal));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().mt(px(6.)).mb(px(2.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(title))
                    .children(list.into_iter().map(|(label, s)| {
                        let cost_str = if s.priced > 0 {
                            let partial = if s.priced < s.turns { format!("（{} 回合价格未知）", s.turns - s.priced) } else { String::new() };
                            format!("≈ {}{partial}", money(s.cost))
                        } else {
                            "价格未知".into()
                        };
                        div()
                            .flex()
                            .gap(px(10.))
                            .text_size(px(12.))
                            .text_color(rgb(0x666d8c))
                            .child(div().w(px(170.)).flex_none().font_weight(FontWeight::MEDIUM).text_color(rgba(INK)).child(label))
                            .child(div().flex_1().min_w_0().child(format!("{} 回合 · 输入 {} · 输出 {} · {cost_str}", s.turns, tokens(s.input), tokens(s.output))))
                    }))
            };
            div()
                .pt(px(10.))
                .pl(px(18.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(group_rows("按天", true, |r| r.day.clone()))
                .child(group_rows("按成员", false, |r| r.name.clone()))
                .child(group_rows("按模型", false, |r| model_text((!r.model.is_empty()).then_some(r.model.as_str()))))
                .into_any_element()
        };

        Some(section_block(&self.motion, "section|ledger", "项目总账", glance, open, body, cx))
    }

    fn plans_section(&mut self, plans: &[PlanDoc], group: &str, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let briefs: Vec<&PlanDoc> = plans.iter().filter(|d| d.brief).collect();
        let long_term: Vec<&PlanDoc> = plans.iter().filter(|d| !d.brief).collect();
        let glance = if !briefs.is_empty() {
            format!("{} 份任务书 · 最近 {} 更新", briefs.len(), when(briefs[0].modified))
        } else if !plans.is_empty() {
            "长期计划".into()
        } else {
            "尚未制定".into()
        };
        let open = self.brain_jobs.is_open("section|docs");

        let body = if !open {
            div().into_any_element()
        } else if plans.is_empty() {
            div()
                .pt(px(10.))
                .my(px(4.))
                .py(px(12.))
                .px(px(4.))
                .text_size(px(13.))
                .line_height(px(23.4))
                .text_color(rgb(0x666d8c))
                .child(format!(
                    "{}尚未制定计划。较长或较复杂的任务，{}会先在 .tongxi/任务书/ 中编写任务书并随进度勾选，需要长期保留的内容写入 .tongxi/计划.md，均显示在此处。",
                    ld(leader, false, true),
                    ld(leader, false, true)
                ))
                .into_any_element()
        } else {
            let mut rows: Vec<AnyElement> = long_term.iter().map(|d| self.plan_doc_row(d, group, leader, cx)).collect();
            rows.extend(self.fold_rest(
                &briefs,
                RECENT,
                "docs",
                "更早的 # 份任务书",
                "确认删除这 # 份？",
                |d| d.file.clone(),
                |this, d, cx| this.plan_doc_row(d, group, leader, cx),
                group,
                cx,
            ));
            div().pt(px(10.)).flex().flex_col().gap(px(8.)).children(rows).into_any_element()
        };

        section_block(&self.motion, "section|docs", "计划与任务书", glance, open, body, cx)
    }

    fn plan_doc_row(&mut self, doc: &PlanDoc, group: &str, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let (done, total, text) = parse_plan_doc_steps(&doc.text);
        let key = format!("plan|{}|{}", if doc.brief { "brief" } else { "plan" }, doc.name);
        let open = self.brain_jobs.is_open(&key);
        let rm_armed = self.brain_jobs.is_rm_armed("docs", std::slice::from_ref(&doc.file));
        let grp = SharedString::from(format!("fold-grp-{key}"));
        let seq = doc.file.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));

        let title = if doc.brief { format!("任务书 · {}", doc.name) } else { "长期计划".into() };
        let summary = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(INK))
                    .group_hover(grp, |d| d.text_color(rgba(ACCENT2)))
                    .child(title),
            )
            .when(!rm_armed && total > 0, |d| {
                let all_done = done == total;
                d.child(state_pill(
                    &format!("{done}/{total}"),
                    if all_done { 0x4a9f7bff } else { 0x6c86b6ff },
                    if all_done { 0x4a9f7b21 } else { 0x6c86b621 },
                ))
            })
            .when(!rm_armed, |d| {
                d.child(div().ml_auto().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(format!("{} 更新", when(doc.modified))))
            })
            .into_any_element();

        let body = if open {
            self.job_md_text_box(&format!("doc:{}", doc.file), &text, seq, false).into_any_element()
        } else {
            div().into_any_element()
        };

        let confirm = if doc.brief { "确认删除？".to_string() } else { format!("{}的长期结论，确认删除？", ld(leader, false, true)) };
        self.fold_row(key, summary, body, group, "docs", vec![doc.file.clone()], &confirm, "删除", cx)
    }

    fn job_meta_block(&self, job: &BrainJob, timing: Option<String>, leader: &str) -> Div {
        let tree = match &job.branch {
            Some(b) => format!("工作树 {b}{}", if job.worktree.is_some() { "" } else { "（已合并或丢弃）" }),
            None => "在项目目录中执行".into(),
        };
        let tree_el: AnyElement = if let Some(wt) = job.worktree.as_ref().filter(|w| !w.is_empty()).cloned() {
            div()
                .id(SharedString::from(format!("job-wt-{}", job.id)))
                .child(tree)
                .tooltip(ui::hover_tip(wt))
                .into_any_element()
        } else {
            div().child(tree).into_any_element()
        };
        let model_effort = match &job.effort {
            Some(e) if !e.is_empty() => format!("{} · {e}", model_text(job.model.as_deref())),
            _ => model_text(job.model.as_deref()),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(16.))
                    .text_size(px(11.5))
                    .text_color(rgb(0x7f86a3))
                    .children(timing)
                    .child(model_effort)
                    .child(tree_el)
                    .child(format!("任务 {}", job.id.chars().take(8).collect::<String>())),
            )
            .when_some(job.usage.as_ref(), |d, u| {
                d.child(div().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(job_bill(u, leader)))
            })
            .when_some(
                job.error.clone().filter(|e| e != "你在派活页取消了"),
                |d, err| d.child(div().text_size(px(12.5)).text_color(rgb(0xb0634f)).child(err)),
            )
    }

    fn live_job_card(&mut self, job: &BrainJob, group: &str, leader: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (label, _, fg, bg) = job_state_look(job);
        let title = job_title(job);
        let task_key = format!("{}|task", job.id);
        let task_open = self.brain_jobs.is_open(&task_key);
        let has_full = job.content.trim() != title;
        let face = self.agent_face(&job.seat);
        let flashed = self.brain_jobs.flash_job.as_deref() == Some(&job.id);
        let flash_a = self.motion.flash_alpha(&format!("job:{}", job.id));
        if flash_a > 0.0 {
            window.request_animation_frame();
        }
        let ring_alpha = if flash_a > 0.0 {
            (140.0 * flash_a).round() as u32
        } else if flashed {
            0x8c
        } else {
            0
        };
        let ring_spread = if flash_a > 0.0 { 1.0 + 3.0 * flash_a } else { 3.0 };

        let stop_key = format!("stop:{}", job.id);
        let armed = self.brain_jobs.armed.contains(&stop_key);
        let busy = self.brain_jobs.busy_actions.contains(&stop_key);
        let jid = job.id.clone();
        let g = group.to_string();
        let leader_msg = format!("已停下，{}会收到说明", ld(leader, false, true));

        let stop_btn = div()
            .id(SharedString::from(format!("btn-{stop_key}")))
            .px(px(14.))
            .py(px(6.))
            .rounded(px(8.))
            .text_size(px(12.))
            .when(armed, |d| d.bg(rgba(0xfff6f3cc)).border_1().border_color(rgba(0xb0634f59)).text_color(rgb(0xb0634f)))
            .when(!armed, |d| d.text_color(rgb(0x4b5373)))
            .when(busy, |d| d.opacity(0.55))
            .when(!busy, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(if armed { rgba(0xfff6f3ff) } else { rgba(0xffffff8c) }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.brain_jobs.armed.contains(&stop_key) {
                            this.brain_jobs.armed.insert(stop_key.clone());
                            cx.notify();
                            return;
                        }
                        this.brain_jobs.armed.remove(&stop_key);
                        this.brain_jobs.busy_actions.insert(stop_key.clone());
                        cx.notify();
                        let g2 = g.clone();
                        let k2 = stop_key.clone();
                        let msg = leader_msg.clone();
                        let task = invoke::<serde_json::Value>(cx, "stop_brain_job", json!({ "conversationId": g, "jobId": jid }));
                        cx.spawn(async move |this, cx| {
                            let res = task.await;
                            let _ = this.update(cx, |this, cx| {
                                this.brain_jobs.busy_actions.remove(&k2);
                                match res {
                                    Ok(_) => {
                                        this.toast(msg, false, cx);
                                        this.refresh_brain_jobs(g2, cx);
                                    }
                                    Err(e) => {
                                        this.toast(e, true, cx);
                                        cx.notify();
                                    }
                                }
                            });
                        })
                        .detach();
                    }))
            })
            .child(if armed { "确认停止？" } else if job.status == "pending" { "取消" } else { "停止" });

        let seat = job.seat.clone();
        let group_open = group.to_string();
        let open_seat_btn = text_button(
            SharedString::from(format!("open-seat-{}", job.id)),
            format!("打开 {} 的会话", job.name),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.select_module(group_open.clone(), seat.clone(), window, cx);
        }));

        let elapsed = span(job.created_at, chrono::Local::now().timestamp_millis());
        let key_click = task_key.clone();
        let task_grp = SharedString::from(format!("task-grp-{}", job.id));
        let full_task_box = (has_full && task_open).then(|| {
            let box_el = self.job_plain_text_box(&format!("job-live:{}", job.id), &job.content, false, true);
            self.motion.apply_fold_in(&task_key, box_el)
        });
        let anchor = self.job_jump_anchor(&job.id);
        div()
            .id(SharedString::from(format!("brain-job-{}", job.id)))
            .relative()
            .rounded(px(12.))
            .bg(rgba(0xffffff4d))
            .when(ring_alpha > 0, |d| d.shadow(vec![ui::ring(rgba((0xa598d8 << 8) | ring_alpha).into(), ring_spread)]))
            .px(px(20.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(anchor)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(ui::face(&face, 24., 8., 1.5))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgba(INK)).child(job.name.clone()))
                    .child(state_pill(label, fg, bg))
                    .child(div().ml_auto().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(format!("{} 派发 · 已进行 {elapsed}", when(job.created_at)))),
            )
            .child(div().text_size(px(14.)).line_height(px(23.1)).text_color(rgba(INK)).child(title))
            .when(has_full, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(SharedString::from(format!("job-task-fold-{}", job.id)))
                                .group(task_grp.clone())
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.5))
                                .text_color(rgb(0x666d8c))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.brain_jobs.toggle_fold(&key_click);
                                    if this.brain_jobs.is_open(&key_click) {
                                        this.motion.open_fold(&key_click);
                                    } else {
                                        this.motion.close_fold(&key_click);
                                    }
                                    cx.notify();
                                }))
                                .child(div().text_color(rgb(0x7f86a3)).child(if task_open { "▾" } else { "▸" }))
                                .child(div().group_hover(task_grp, |d| d.text_color(rgba(ACCENT2))).child("任务全文")),
                        )
                        .children(full_task_box),
                )
            })
            .child(self.job_meta_block(job, None, leader))
            .child(div().flex().items_center().gap(px(12.)).pt(px(2.)).child(stop_btn).child(open_seat_btn))
            .into_any_element()
    }

    fn ended_jobs_section(&mut self, ended: &[&BrainJob], group: &str, leader: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let latest = ended
            .iter()
            .map(|j| j.finished_at.unwrap_or(j.created_at))
            .max()
            .unwrap_or(0);
        let glance = format!("{} 件 · 最近 {}", ended.len(), when(latest));
        let open = self.brain_jobs.is_open("section|ended");
        let any_flash = self.brain_jobs.flash_job.is_some()
            || ended.iter().any(|j| self.motion.flash_alpha(&format!("job:{}", j.id)) > 0.0);
        if any_flash {
            window.request_animation_frame();
        }

        let body = if !open {
            div().into_any_element()
        } else {
            let rows = self.fold_rest(
                ended,
                RECENT,
                "jobs",
                "更早的 # 件",
                "确认删除这 # 件？",
                |j| j.id.clone(),
                |this, j, cx| this.ended_job_row(j, group, leader, cx),
                group,
                cx,
            );
            div().pt(px(10.)).flex().flex_col().gap(px(8.)).children(rows).into_any_element()
        };

        section_block(&self.motion, "section|ended", "已结束的任务", glance, open, body, cx)
    }

    fn ended_job_row(&mut self, job: &BrainJob, group: &str, leader: &str, cx: &mut Context<Self>) -> AnyElement {
        let (label, _, fg, bg) = job_state_look(job);
        let key = format!("job|{}", job.id);
        let open = self.brain_jobs.is_open(&key);
        let rm_armed = self.brain_jobs.is_rm_armed("jobs", std::slice::from_ref(&job.id));
        let grp = SharedString::from(format!("fold-grp-{key}"));
        let flashed = self.brain_jobs.flash_job.as_deref() == Some(&job.id);
        let flash_a = self.motion.flash_alpha(&format!("job:{}", job.id));
        let flash_bg_alpha = if flash_a > 0.0 {
            (51.0 * flash_a).round() as u32
        } else if flashed {
            0x33
        } else {
            0
        };
        let end_at = job.finished_at.unwrap_or(job.created_at);
        let seq = job.id.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));

        let anchor = self.job_jump_anchor(&job.id);
        let summary = div()
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(flash_bg_alpha > 0, |d| d.bg(rgba((0xa598d8 << 8) | flash_bg_alpha)).rounded(px(6.)).px(px(4.)))
            .child(anchor)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(INK))
                    .group_hover(grp, |d| d.text_color(rgba(ACCENT2)))
                    .child(format!("{} · {}", job.name, job_title(job))),
            )
            .when(!rm_armed, |d| {
                d.child(state_pill(label, fg, bg))
                    .child(div().flex_none().text_size(px(11.5)).text_color(rgb(0x7f86a3)).child(when(end_at)))
            })
            .into_any_element();

        let body = if open {
            let seat = job.seat.clone();
            let group_open = group.to_string();
            let timing = format!("{} 派发 · 用时 {}", when(job.created_at), span(job.created_at, end_at));
            let content_box = self.job_plain_text_box(&format!("job-ended:{}:content", job.id), &job.content, false, false);
            let result_box = job
                .result
                .as_ref()
                .filter(|r| !r.is_empty())
                .map(|res| self.job_md_text_box(&format!("job-ended:{}:result", job.id), res, seq, false));
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(self.job_meta_block(job, Some(timing), leader))
                .child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("任务全文"))
                .child(content_box)
                .when_some(result_box, |d, rb| {
                    d.child(div().text_size(px(12.)).text_color(rgb(0x666d8c)).child("提交的结果"))
                        .child(rb)
                })
                .child(div().pt(px(2.)).flex().child(
                    text_button(SharedString::from(format!("ended-open-seat-{}", job.id)), format!("打开 {} 的会话", job.name))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_module(group_open.clone(), seat.clone(), window, cx);
                        })),
                ))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        self.fold_row(key, summary, body, group, "jobs", vec![job.id.clone()], "确认删除？", "删除", cx)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        brain_jobs_stamp, center_scroll_y, every_text, job_live, job_title, model_text, money,
        parse_plan_doc_steps, prune_armed, span, tokens, when, BrainJobsState,
    };
    use crate::types::BrainOverview;

    fn sample_overview() -> BrainOverview {
        let raw = r#"{
            "seat": "claude-win-brain",
            "chat": "chat-brain-1",
            "waiting": 2,
            "jobs": [
                {
                    "hidden": false,
                    "id": "job-live-1",
                    "seat": "codex-win",
                    "name": "Codex",
                    "chat": "chat-codex",
                    "content": "实现布局",
                    "status": "running",
                    "created_at": 1700000000000
                },
                {
                    "hidden": false,
                    "id": "job-done-1",
                    "seat": "codex-win",
                    "name": "Codex",
                    "chat": "chat-codex",
                    "content": "完成测试",
                    "status": "done",
                    "created_at": 1700000000000,
                    "finished_at": 1700000060000
                }
            ],
            "plans": [
                { "name": "任务书1", "file": "任务书/任务书1.md", "brief": true, "text": "- [x] done", "modified": 1700000000000 }
            ],
            "requests": [
                { "id": "req-1", "direction": "out", "project": "下游", "status": "open", "rounds": 1, "content": "x", "created_at": 1700000000000, "updated_at": 1700000000000 }
            ],
            "watches": [
                { "id": "w-1", "note": "检查 CI", "every_minutes": 15, "next_at": 1700001000000, "once": false, "status": "active", "fired": 0, "created_at": 1700000000000 }
            ]
        }"#;
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn center_scroll_math_clamps_properly() {
        assert_eq!(center_scroll_y(100.0, 40.0, 600.0, 1200.0), 0.0);
        assert_eq!(center_scroll_y(800.0, 40.0, 600.0, 1200.0), 520.0);
        assert_eq!(center_scroll_y(1500.0, 40.0, 600.0, 1200.0), 1200.0);
    }

    #[test]
    fn open_fold_persist_writes_section_key() {
        // `BrainJobsState::default()` 会读 `hub.brain-blocks`，`open_fold_persist` 会写回去。
        // 偏好是进程级单例，这里先隔离到一次性目录，免得读到真实用户目录（或别的并发测试、
        // 上一轮测试）残留的 section 键，导致首个断言偶发失败。
        let _prefs = crate::prefs::testing::IsolatedPrefs::new("brain-blocks");
        let mut state = BrainJobsState::default();
        assert!(!state.is_open("section|ended"));
        state.open_fold_persist("section|ended");
        assert!(state.is_open("section|ended"));
        assert!(state.is_rm_armed("jobs", &[]) == false);
        // 重新构造只应看到自己写下的东西（证明读写都落在隔离目录）。
        assert!(BrainJobsState::default().is_open("section|ended"));
    }

    #[test]
    fn prunes_stale_armed_keys() {
        let ov = sample_overview();
        let mut armed: HashSet<String> = [
            "stop:job-live-1".to_string(),
            "stop:job-done-1".to_string(),
            "stop:missing".to_string(),
            "cancel:req-1".to_string(),
            "cancel:req-gone".to_string(),
            "watch:remove:w-1".to_string(),
            "watch:remove:w-gone".to_string(),
            "rm:jobs:job-done-1".to_string(),
            "rm:jobs:job-done-1,missing".to_string(),
            "rm:docs:任务书/任务书1.md".to_string(),
            "rm:docs:gone.md".to_string(),
        ]
        .into_iter()
        .collect();
        prune_armed(&mut armed, &ov);
        assert!(armed.contains("stop:job-live-1"));
        assert!(!armed.contains("stop:job-done-1"));
        assert!(!armed.contains("stop:missing"));
        assert!(armed.contains("cancel:req-1"));
        assert!(!armed.contains("cancel:req-gone"));
        assert!(armed.contains("watch:remove:w-1"));
        assert!(!armed.contains("watch:remove:w-gone"));
        assert!(armed.contains("rm:jobs:job-done-1"));
        assert!(!armed.contains("rm:jobs:job-done-1,missing"));
        assert!(armed.contains("rm:docs:任务书/任务书1.md"));
        assert!(!armed.contains("rm:docs:gone.md"));
    }

    #[test]
    fn stamp_dedups_within_minute_and_changes_on_busy_or_minute_tick() {
        let mut ov = sample_overview();
        let s1 = brain_jobs_stamp(&ov, false, 60_000);
        let s2 = brain_jobs_stamp(&ov, false, 65_000);
        let s3 = brain_jobs_stamp(&ov, false, 120_000);
        let s_busy = brain_jobs_stamp(&ov, true, 65_000);
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
        assert_ne!(s1, s_busy);

        // 全部结束且无待机时，分钟变化不再触发刷新
        ov.jobs.retain(|j| !job_live(j));
        ov.watches.clear();
        assert_eq!(
            brain_jobs_stamp(&ov, false, 60_000),
            brain_jobs_stamp(&ov, false, 180_000)
        );
    }

    #[test]
    fn formats_chinese_month_day_time() {
        let formatted = when(1_700_000_000_000);
        assert!(formatted.contains('月') && formatted.contains('日'));
        assert!(!formatted.contains('/'));
    }

    #[test]
    fn formatting_helpers_match_ts() {
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(86_000), "8.6 万");
        assert_eq!(money(0.004), "<$0.01");
        assert_eq!(money(1.234), "$1.23");
        assert_eq!(model_text(None), "会话默认模型");
        assert_eq!(model_text(Some(r#"["anthropic","claude-sonnet"]"#)), "anthropic / claude-sonnet");
        assert_eq!(model_text(Some("gpt-5")), "gpt-5");
        assert_eq!(every_text(30), "每 30 分钟");
        assert_eq!(every_text(60), "每小时");
        assert_eq!(every_text(120), "每 2 小时");
        assert_eq!(every_text(1440), "每天");
        assert_eq!(every_text(2880), "每 2 天");
        assert_eq!(span(0, 20_000), "不到 1 分钟");
        assert_eq!(span(0, 4 * 60_000), "4 分钟");
        assert_eq!(span(0, 125 * 60_000), "2 小时 5 分");
    }

    #[test]
    fn parses_plan_doc_checkboxes() {
        let md = "# 任务\n- [x] 第一步\n-  [ ] 第二步\n* \t[x] 星号\n1.\t[X] 第三步";
        let (done, total, rendered) = parse_plan_doc_steps(md);
        assert_eq!((done, total), (3, 4));
        assert!(rendered.contains("- ☑ 第一步"));
        assert!(rendered.contains("- ☐ 第二步"));
        assert!(rendered.contains("* ☑ 星号"));
        assert!(rendered.contains("1. ☑ 第三步"));
    }

    #[test]
    fn brain_overview_json_deserializes_full_payload() {
        let raw = r#"{
            "seat": "claude-win-brain",
            "chat": "chat-brain-1",
            "waiting": 2,
            "jobs": [
                {
                    "hidden": false,
                    "id": "job-12345678",
                    "seat": "codex-win",
                    "name": "Codex",
                    "chat": "chat-codex",
                    "content": "【所在步骤】实现布局\n详细要求",
                    "model": "gpt-5.3",
                    "effort": "high",
                    "worktree": "D:/wt",
                    "branch": "tongxi/wt",
                    "status": "running",
                    "created_at": 1700000000000,
                    "usage": {
                        "usage": { "inputTokens": 12000, "cachedReadTokens": 8000, "cachedWriteTokens": 1000, "outputTokens": 500 },
                        "cost": 0.12,
                        "brain_cost": 0.35
                    }
                }
            ],
            "plans": [
                { "name": "任务书1", "file": "任务书/任务书1.md", "brief": true, "text": "- [x] done\n- [ ] todo", "modified": 1700000000000 }
            ],
            "steps": [
                { "id": 1, "title": "步骤一", "status": "done", "owner": "codex-win", "name": "Codex", "depends": [] },
                { "id": 2, "title": "步骤二", "status": "waiting", "owner": "你", "depends": [1], "wait_key": "k1", "note": "请确认" }
            ],
            "history": [
                { "id": 10, "archived_at": 1699900000000, "steps": null }
            ],
            "usage": {
                "brain_today": { "turns": 3, "input": 10000, "cache_read": 5000, "cache_write": 1000, "output": 800, "cost": 0.25 },
                "brain_total": { "turns": 10, "input": 50000, "cache_read": 20000, "cache_write": 5000, "output": 3000, "cost": 1.5 },
                "context": 42000
            },
            "ledger": [
                { "day": "2026-12-14", "name": "主脑", "model": "claude-opus", "turns": 5, "input": 20000, "output": 2000, "cost": 0.9, "priced": 5 }
            ],
            "requests": [
                { "id": "req-1", "direction": "out", "project": "下游", "status": "open", "rounds": 2, "content": "请帮忙验证", "last": "正在跑", "created_at": 1700000000000, "updated_at": 1700000100000 }
            ],
            "watches": [
                { "id": "w-1", "note": "检查 CI", "every_minutes": 15, "next_at": 1700001000000, "check_cmd": "gh run list", "once": false, "status": "active", "fired": 3, "created_at": 1700000000000 }
            ]
        }"#;
        let ov: BrainOverview = serde_json::from_str(raw).unwrap();
        assert_eq!(ov.seat, "claude-win-brain");
        assert_eq!(ov.waiting, 2);
        assert_eq!(ov.jobs.len(), 1);
        assert!(job_live(&ov.jobs[0]));
        assert_eq!(job_title(&ov.jobs[0]), "实现布局");
        assert_eq!(ov.steps.len(), 2);
        assert_eq!(ov.history[0].steps.len(), 0);
        assert_eq!(ov.usage.context, Some(42000));
        assert_eq!(ov.requests[0].direction, "out");
        assert_eq!(ov.watches[0].fired, 3);
    }
}
