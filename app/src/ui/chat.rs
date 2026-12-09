//! The agent view: tab strip header, transcript + composer column (two side
//! by side in a split), the "On <repo>" tool list, the side panel (Changes /
//! Browser / Terminal / Files) and drop targets for dragged chats.

use std::path::Path;

use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use lary_agents::git;
use lary_core::{Environment, Part, Session, ToolKind, ToolStatus};
use lary_formats::ExportFormat;

use super::composer::Composer;
use super::right::RightPane;
use super::transcript::Transcript;
use super::{open_tool, AgentGlyph, Dropdown, MenuItem, SidebarToggle};
use crate::icons::{Icon, I};
use crate::state::{use_app, use_ui, ChatTab, Modal, Panes, RightTab, TabCtx, View};

/// Changes whenever the agent may have changed files: a file edit or a shell
/// command finished. Git status is re-read on this, never per token.
pub fn change_key(s: &Session) -> usize {
    s.messages
        .iter()
        .flat_map(|m| m.tool_calls())
        .filter(|t| (t.kind.is_mutation() || t.kind == ToolKind::Shell) && !matches!(t.status, ToolStatus::Running | ToolStatus::Pending | ToolStatus::Approval))
        .count()
}

/// A real commit message for an agent's work: the chat title as the subject
/// (≤ 72 chars) and the agent's closing summary as the body.
pub fn commit_message(title: &str, summary: &str) -> String {
    let mut subject: String = title.lines().next().unwrap_or("").trim().to_string();
    if subject.is_empty() {
        subject = "Update from Lary agent".into();
    }
    if subject.chars().count() > 72 {
        subject = subject.chars().take(71).collect::<String>().trim_end().to_string() + "…";
    }
    let mut body: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in summary.lines() {
        let l = line.trim_end();
        if l.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let plain = l.replace("**", "").replace('`', "");
        if plain.trim().is_empty() && body.last().map(|b| b.is_empty()).unwrap_or(true) {
            continue;
        }
        body.push(plain);
        if body.len() >= 20 {
            break;
        }
    }
    while body.last().map(|b| b.trim().is_empty()).unwrap_or(false) {
        body.pop();
    }
    if body.is_empty() {
        subject
    } else {
        format!("{subject}\n\n{}", body.join("\n"))
    }
}

/// A session: its chat (or one of its subagents' transcripts, `sub`), with
/// the side panel, the session rail or a second session beside it.
#[component]
pub fn AgentView(id: String, #[props(default)] sub: Option<String>) -> Element {
    let mut app = use_app();
    let (right_open, panel_full) = use_ui(|u| (u.right_open, u.panel_full))();
    let loaded = app.open.read().contains_key(&id);
    // The chat area split into widgets, this chat's among them.
    let panes = app.panes.read().clone().filter(|p| p.count() > 1 && p.has(&id));
    let mut dragging = use_signal(|| false);
    let mut last_press = use_signal(|| None::<std::time::Instant>);
    if !loaded {
        return rsx! { div { class: "empty-state", "Loading…" } };
    }
    if let Some(tree) = panes {
        return rsx! { PanesView { tree, active: id.clone(), sub } };
    }
    // With the session rail, the header runs the whole width and the rail
    // sits under it; beside the panel, the chat's column keeps its header.
    let rail = !right_open;
    // One of the chat's own tools shown in its place.
    let tool = super::right::chat_tools(&id).shown;
    let col_class = format!(
        "chat-col primary{}{}{}{}",
        if right_open { " fixed" } else { "" },
        if rail { " bare" } else { "" },
        if sub.is_some() { " showing-sub" } else { "" },
        if tool.is_some() { " tool-on" } else { "" },
    );
    rsx! {
        div { class: "agent-frame with-toggle",
        PanelToggle {}
        if rail {
            ChatHeader { id: id.clone() }
        }
        div { class: if right_open && panel_full { "agent-body panel-full" } else { "agent-body" },
            div {
                class: "{col_class}",
                "data-session": "{id}",
                if !rail {
                    ChatHeader { id: id.clone() }
                }
                // The chat stays laid out under a subagent's transcript or a
                // tool of its own, so going back finds it as it was.
                ChatColumn { id: id.clone(), input_id: "composer-input" }
                if let Some(st) = sub.clone().filter(|_| tool.is_none()) {
                    div { key: "{st}", class: "sub-layer",
                        super::tasks::SubagentTranscript { session_id: id.clone(), tool_id: st }
                    }
                }
                if let Some(t) = tool {
                    ToolLayer { id: id.clone(), tab: t }
                }
                if right_open {
                    div {
                        class: if dragging() { "resizer dragging" } else { "resizer" },
                        title: "Drag to resize · double-click to fit the window",
                        onmousedown: move |_| {
                            if super::second_press(&mut last_press.write()) {
                                let (win_w, side) = { let ui = app.ui.peek(); (ui.win_w, ui.sidebar_open) };
                                let sidebar = side.then(|| app.config.peek().settings.sidebar_width);
                                let w = super::auto_chat_width(win_w, sidebar);
                                app.update_config(|c| c.settings.chat_width = w);
                            } else {
                                dragging.set(true);
                            }
                        },
                    }
                }
            }
            if right_open {
                RightPane { id: id.clone() }
            } else {
                SessionRail { id: id.clone() }
            }
            DropZones { target: Some(id.clone()) }
            if dragging() {
                div {
                    style: "position: fixed; inset: 0; z-index: 300; cursor: col-resize;",
                    onmousemove: move |e| {
                        let side = if app.ui.read().sidebar_open { app.config.read().settings.sidebar_width as f64 } else { 0.0 };
                        let w = (e.client_coordinates().x - side).clamp(420.0, 1400.0) as u32;
                        app.config.write().settings.chat_width = w;
                    },
                    onmouseup: move |_| {
                        dragging.set(false);
                        app.save_config();
                    },
                }
            }
        }
        }
    }
}

/// Transcript, background tasks, changes bar and composer of one session.
#[component]
fn ChatColumn(id: String, input_id: &'static str) -> Element {
    rsx! {
        Transcript { key: "t-{id}", id: id.clone() }
        // Its own box per chat (a list of one, so the key is honored):
        // what was typed in each stays with it.
        for k in [id.clone()] {
            Composer { key: "c-{k}", session_id: Some(k.clone()), input_id }
        }
    }
}

/// What the session rail shows about a session.
#[derive(Clone, PartialEq)]
struct RailInfo {
    agent: lary_core::AgentKind,
    model: Option<String>,
    /// The user's own agent the chat runs as (Claude Code's `--agent`).
    run_as: Option<String>,
    workspace: Option<String>,
    branch: Option<String>,
    env: String,
    created: chrono::DateTime<chrono::Utc>,
    updated: chrono::DateTime<chrono::Utc>,
    /// When the latest prompt was sent (how long the agent has worked).
    turn_started: Option<chrono::DateTime<chrono::Utc>>,
    prompts: usize,
    input: u64,
    output: u64,
    cache: u64,
    cost: Option<f64>,
    /// Tokens in the model's context at the latest reply, and its window.
    context: Option<(u64, Option<u64>)>,
    plan: Vec<(String, lary_core::PlanStatus)>,
    /// Latest tool steps: (title, running, failed).
    recent: Vec<(String, bool, bool)>,
    /// Changed files (name, path, +, -), most changed first, and the total.
    files: Vec<(String, String, u32, u32)>,
    files_total: (usize, u32, u32),
    /// Running background work: (title, is a subagent).
    tasks: Vec<(String, bool)>,
}

/// The model a chat runs on: as picked, else as its replies say.
fn model_of(s: &Session) -> Option<String> {
    s.model.clone().or_else(|| s.messages.iter().rev().find_map(|m| m.model.clone()))
}

/// The context in use at the latest call, as the agent reported it (a reply
/// spanning several calls sums their tokens, so its usage cannot tell), and
/// the window (the model's known size when the agent didn't say).
pub fn context_of(s: &Session) -> Option<(u64, Option<u64>)> {
    let model = model_of(s);
    s.messages.iter().rev().find_map(|m| m.usage.as_ref().and_then(|u| u.context_tokens.map(|c| (c, u.context_window)))).or(s.usage.context_tokens.map(|c| (c, s.usage.context_window))).map(|(used, window)| {
        (used, window.or_else(|| model.as_deref().and_then(lary_core::models::lookup).and_then(|m| m.context)))
    })
}

/// What a chat cost: as the agent reported it, else from the model's price.
pub fn cost_of(s: &Session) -> Option<f64> {
    s.usage.cost_usd.or_else(|| {
        let price = lary_core::models::price(model_of(s).as_deref()?)?;
        let u = &s.usage;
        Some(price.cost(u.input_tokens, u.output_tokens + u.reasoning_tokens, u.cache_read_tokens, u.cache_write_tokens)).filter(|c| *c > 0.0)
    })
}

fn rail_info(s: &Session) -> RailInfo {
    use lary_core::{PlanStatus, Role};
    let model_raw = model_of(s);
    let context = context_of(s);
    let cost = cost_of(s);
    // The newest to-do list, from a plan part or the call that wrote it.
    let plan = s
        .messages
        .iter()
        .rev()
        .flat_map(|m| m.parts.iter().rev())
        .find_map(|p| match p {
            Part::Plan { entries } => Some(entries.clone()),
            Part::Tool(t) if t.kind == ToolKind::Todo => lary_formats::util::plan_from(&t.input),
            _ => None,
        })
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.content, e.status))
        .collect::<Vec<(String, PlanStatus)>>();
    let mut recent = Vec::new();
    'outer: for m in s.messages.iter().rev() {
        for t in m.tool_calls().collect::<Vec<_>>().into_iter().rev() {
            if matches!(t.kind, ToolKind::Think | ToolKind::Todo) {
                continue;
            }
            // Worded as the transcript words it.
            recent.push((super::transcript::step_label(t, &s.messages), t.is_active(), t.is_error || t.status == ToolStatus::Failed));
            if recent.len() == 5 {
                break 'outer;
            }
        }
    }
    let mut changed = s.changed_files();
    let files_total = (changed.len(), changed.iter().map(|f| f.added).sum(), changed.iter().map(|f| f.removed).sum());
    changed.sort_by_key(|f| std::cmp::Reverse(f.added + f.removed));
    let files = changed
        .into_iter()
        .take(5)
        .map(|f| {
            let name = Path::new(&f.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.path.clone());
            (name, f.path, f.added, f.removed)
        })
        .collect();
    let tasks = lary_core::lsf::active_tasks(&s.messages)
        .into_iter()
        // By what it does ("Echo test"), not its type ("general-purpose").
        .map(|t| (t.task_label().or_else(|| t.agent_name.clone()).or_else(|| t.title.clone()).unwrap_or_else(|| t.describe()), t.is_subagent()))
        .collect();
    RailInfo {
        agent: s.agent.clone(),
        model: model_raw.as_deref().map(lary_core::models::display_name),
        run_as: s.run_as.clone(),
        workspace: s.workspace.as_ref().map(|w| if w.name.is_empty() { w.path.clone() } else { w.name.clone() }),
        branch: s.workspace.as_ref().and_then(|w| w.branch.clone()),
        env: match &s.environment {
            Environment::Worktree { .. } => "Worktree".into(),
            Environment::Ssh { host, .. } => format!("SSH · {host}"),
            Environment::Local => "This PC".into(),
        },
        created: s.created_at,
        updated: s.updated_at,
        turn_started: s.messages.iter().rev().find(|m| m.role == Role::User).map(|m| m.created_at),
        prompts: s.messages.iter().filter(|m| m.role == Role::User).count(),
        input: s.usage.input_tokens,
        output: s.usage.output_tokens + s.usage.reasoning_tokens,
        cache: s.usage.cache_read_tokens + s.usage.cache_write_tokens,
        cost,
        context,
        plan,
        recent,
        files,
        files_total,
        tasks,
    }
}

/// "12m", "3h 5m", "4d 2h": how long something has run.
fn span_short(d: chrono::Duration) -> String {
    let m = d.num_minutes().max(0);
    match m {
        0 => format!("{}s", d.num_seconds().max(0)),
        1..=59 => format!("{m}m"),
        60..=1439 => format!("{}h {}m", m / 60, m % 60),
        _ => format!("{}d {}h", m / 1440, m % 1440 / 60),
    }
}

/// The column beside the chat while the side panel is closed: the session
/// at a glance (agent, context, to-dos, activity, changes, background work)
/// and its tools. Folds down to icons.
#[component]
fn SessionRail(id: String) -> Element {
    let _m = crate::perf::mark("draw: session rail");
    let app = use_app();
    let collapsed = app.config.read().settings.session_rail_collapsed;
    // One frame whose width animates between the folded card and the full
    // rail, so the chat beside it eases instead of jumping.
    rsx! {
        div { class: if collapsed { "rail-wrap folded" } else { "rail-wrap" },
            RailBody { id }
        }
    }
}

#[component]
fn RailBody(id: String) -> Element {
    use lary_core::PlanStatus;
    let mut app = use_app();
    let id_m = id.clone();
    let info = use_memo(move || app.with_session(&id_m, rail_info));
    let collapsed = app.config.read().settings.session_rail_collapsed;
    let running = app.is_active(&id);
    let Some(h) = info() else { return rsx! {} };
    let toggle = move |_| app.update_config(|c| c.settings.session_rail_collapsed = !c.settings.session_rail_collapsed);
    let tasks_badge = (!h.tasks.is_empty()).then(|| h.tasks.len().to_string());
    if collapsed {
        return rsx! {
            div { class: "tools-col collapsed",
                div { class: "rail-head",
                    button { class: "icon-btn", title: "Show session details", onclick: toggle, Icon { i: I::ChevronsLeft, size: 15, stroke: 1.6 } }
                }
                ToolLink { tab: RightTab::Changes, icon: I::Diff, label: "Changes", icon_only: true }
                ToolLink { tab: RightTab::Browser, icon: I::Globe, label: "Browser", icon_only: true }
                ToolLink { tab: RightTab::Terminal, icon: I::Terminal, label: "Terminal", icon_only: true }
                ToolLink { tab: RightTab::Files, icon: I::Files, label: "Files", icon_only: true }
                ToolLink { tab: RightTab::Tasks, icon: I::Workflow, label: "Background Tasks", icon_only: true, badge: tasks_badge }
            }
        };
    }
    let now = chrono::Utc::now();
    let status = match (running, h.turn_started) {
        (true, Some(t)) => format!("Working · {}", span_short(now - t)),
        (true, None) => "Working".to_string(),
        (false, _) => format!("Idle · {}", crate::state::rel_time(h.updated)),
    };
    let started = h.created.with_timezone(&chrono::Local).format("%b %-d, %H:%M").to_string();
    let lifetime = span_short(h.updated - h.created);
    let fmt = super::usage::fmt_tokens;
    let (ctx_used, ctx_max) = h.context.unwrap_or((0, None));
    let ctx_pct = ctx_max.filter(|m| *m > 0).map(|m| (ctx_used as f64 / m as f64 * 100.0).clamp(0.0, 100.0));
    let ctx_sev = match ctx_pct {
        Some(p) if p >= 85.0 => "crit",
        Some(p) if p >= 65.0 => "warn",
        _ => "",
    };
    let done = h.plan.iter().filter(|(_, st)| *st == PlanStatus::Completed).count();
    let plan_more = h.plan.len().saturating_sub(7);
    let (fcount, fadd, frem) = h.files_total;
    rsx! {
        div { class: "tools-col",
            div { class: "rail-head",
                span { class: "h", if let Some(w) = &h.workspace { "On {w}" } else { "Session" } }
                button { class: "icon-btn", title: "Collapse", onclick: toggle, Icon { i: I::ChevronsRight, size: 15, stroke: 1.6 } }
            }
            div { class: "rail-card",
                div { class: "who",
                    AgentGlyph { kind: h.agent.clone() }
                    span { class: "a", "{h.agent.display_name()}" }
                    if let Some(m) = &h.model { span { class: "m", title: "{m}", "{m}" } }
                }
                if let Some(a) = &h.run_as {
                    div { class: "rail-line run-as", title: "This chat runs as your {a} agent: its instructions, tools and MCP servers",
                        Icon { i: I::Orbit, size: 12, stroke: 1.6 }
                        span { "{a} agent" }
                    }
                }
                div { class: "rail-line",
                    if running { super::loaders::Orbit { size: 12 } } else { span { class: "dot" } }
                    span { "{status}" }
                }
                div { class: "rail-line",
                    Icon { i: I::GitBranch, size: 12, stroke: 1.6 }
                    span { title: "{h.env}", if let Some(b) = &h.branch { "{b} · {h.env}" } else { "{h.env}" } }
                }
                div { class: "rail-line muted",
                    Icon { i: I::Clock, size: 12, stroke: 1.6 }
                    span { title: "Started {started}", "{h.prompts} prompts · {lifetime} · since {started}" }
                }
            }

            // ---- context and usage
            if h.context.is_some() || h.input + h.output > 0 {
                div { class: "rail-sec",
                    div { class: "rail-sec-head", span { "Context" }
                        if let Some(p) = ctx_pct { span { class: "meta", "{p:.0}%" } }
                    }
                    if let Some(p) = ctx_pct {
                        div { class: "rail-bar {ctx_sev}", div { class: "fill", style: "width: {p:.1}%;" } }
                    }
                    div { class: "rail-stats",
                        if ctx_used > 0 {
                            span { title: "Tokens in the model's context at the latest reply",
                                if let Some(m) = ctx_max { "{fmt(ctx_used)} of {fmt(m)}" } else { "{fmt(ctx_used)} in context" }
                            }
                        }
                    }
                    div { class: "rail-stats",
                        span { title: "Input tokens", "{fmt(h.input)} in" }
                        span { title: "Output tokens", "{fmt(h.output)} out" }
                        if h.cache > 0 { span { title: "Cache reads and writes", "{fmt(h.cache)} cache" } }
                        if let Some(c) = h.cost { span { title: "Cost (estimated from list prices when the agent does not report it)", "${c:.2}" } }
                    }
                }
            }

            // ---- to-dos
            if !h.plan.is_empty() {
                div { class: "rail-sec",
                    div { class: "rail-sec-head", span { "To-dos" } span { class: "meta", "{done} of {h.plan.len()}" } }
                    div { class: "rail-bar", div { class: "fill ok", style: "width: {done as f64 / h.plan.len() as f64 * 100.0:.1}%;" } }
                    for (i, (text, st)) in h.plan.iter().take(7).enumerate() {
                        div { key: "{i}", class: match st { PlanStatus::Completed => "rail-todo done", PlanStatus::InProgress => "rail-todo now", _ => "rail-todo" },
                            span { class: "box", if *st == PlanStatus::Completed { Icon { i: I::Check, size: 9, stroke: 3.0 } } }
                            span { class: "t", title: "{text}", "{text}" }
                        }
                    }
                    if plan_more > 0 { div { class: "rail-more", "+{plan_more} more" } }
                }
            }

            // ---- latest activity
            if !h.recent.is_empty() {
                div { class: "rail-sec",
                    div { class: "rail-sec-head", span { "Activity" } }
                    for (i, (title, active, failed)) in h.recent.iter().enumerate() {
                        div { key: "{i}", class: if *failed { "rail-act failed" } else { "rail-act" },
                            span { class: "ic",
                                if *active { super::loaders::Orbit { size: 12 } }
                                else if *failed { Icon { i: I::X, size: 11, stroke: 2.0 } }
                                else { Icon { i: I::Check, size: 11, stroke: 2.0 } }
                            }
                            span { class: "t", title: "{title}", "{title}" }
                        }
                    }
                }
            }

            // ---- changed files
            if fcount > 0 {
                div { class: "rail-sec",
                    div { class: "rail-sec-head", span { "Files changed · {fcount}" }
                        span { class: "meta", span { class: "add", "+{fadd}" } " " span { class: "del", "-{frem}" } }
                    }
                    for (name, path, a, r) in h.files.iter().cloned() {
                        button { key: "{path}", class: "rail-file", title: "{path}",
                            onclick: move |_| {
                                let mut ui = app.ui.write();
                                ui.open_panel(RightTab::Changes, false);
                                ui.reveal_file = Some(path.clone());
                            },
                            span { class: "t", "{name}" }
                            span { class: "add", "+{a}" }
                            span { class: "del", "-{r}" }
                        }
                    }
                }
            }

            // ---- background work
            if !h.tasks.is_empty() {
                div { class: "rail-sec",
                    div { class: "rail-sec-head", span { "Running in background · {h.tasks.len()}" } }
                    for (i, (title, sub)) in h.tasks.iter().take(4).enumerate() {
                        button { key: "{i}", class: "rail-act link", onclick: move |_| app.ui.write().open_panel(RightTab::Tasks, false),
                            span { class: "ic", super::loaders::Stamp { size: 12 } }
                            Icon { i: if *sub { I::Orbit } else { I::Prompt }, size: 12, stroke: 1.6 }
                            span { class: "t", title: "{title}", "{title}" }
                        }
                    }
                }
            }

            div { class: "rail-sec",
                div { class: "rail-sec-head", span { "Tools" } }
                ToolLink { tab: RightTab::Changes, icon: I::Diff, label: "Changes" }
                ToolLink { tab: RightTab::Browser, icon: I::Globe, label: "Browser" }
                ToolLink { tab: RightTab::Terminal, icon: I::Terminal, label: "Terminal" }
                ToolLink { tab: RightTab::Files, icon: I::Files, label: "Files" }
                ToolLink { tab: RightTab::Tasks, icon: I::Workflow, label: "Background Tasks", badge: tasks_badge }
            }
        }
    }
}

#[component]
fn ToolLink(tab: RightTab, icon: I, label: &'static str, #[props(default)] icon_only: bool, #[props(default)] badge: Option<String>) -> Element {
    let app = use_app();
    rsx! {
        button { class: "tool-link", title: if icon_only { label } else { "" }, onclick: move |_| open_tool(app, tab),
            span { class: "ic", Icon { i: icon, size: 16, stroke: 1.5 } }
            if !icon_only { span { class: "lb", "{label}" } }
            if let Some(b) = badge { span { class: "badge", "{b}" } }
        }
    }
}

/// What the header shows about a session (memoized: a streaming reply never
/// re-renders the header).
#[derive(Clone, PartialEq)]
struct HeadInfo {
    /// The project's name and folder (none for Home).
    repo: (String, String),
    env: (I, String),
    pinned: bool,
    archived: bool,
    has_cwd: bool,
    /// The latest pull request the agent opened: (number, url, repository).
    pr: Option<(u64, String, String)>,
}

/// `home`: the Home project's name, for a chat in no project folder (it's
/// Home's).
fn head_info(s: &Session, home: &str) -> HeadInfo {
    let env = match &s.environment {
        Environment::Worktree { branch, .. } => (I::Layers, format!("Worktree · {branch}")),
        Environment::Ssh { host, .. } => (I::Server, format!("SSH · {host}")),
        Environment::Local => (I::Laptop, "This PC".to_string()),
    };
    HeadInfo {
        repo: match s.workspace.as_ref() {
            Some(w) => (if w.name.is_empty() { w.path.clone() } else { w.name.clone() }, w.path.clone()),
            None => (home.to_string(), String::new()),
        },
        env,
        pinned: s.pinned,
        archived: s.archived,
        has_cwd: s.cwd().is_some(),
        pr: s.extra.get("pull_requests").and_then(|p| p.as_array()).and_then(|p| p.last()).and_then(|p| {
            let url = p["url"].as_str()?.to_string();
            Some((p["number"].as_u64().unwrap_or(0), url, p["repository"].as_str().unwrap_or_default().to_string()))
        }),
    }
}

/// The chat's header: its row of tabs (its own and its subagents', then
/// the tools opened in it, then "+").
#[component]
fn ChatHeader(id: String) -> Element {
    let _m = crate::perf::mark("draw: chat header");
    let mut app = use_app();
    let id_m = id.clone();
    let info = use_memo(move || {
        let home = app.config.read().home_project().name;
        app.with_session(&id_m, |s| head_info(s, &home))
    });
    let mut menu = use_signal(|| false);
    let Some(h) = info() else { return rsx! {} };
    let (id_c, id_d, id_e, id_f, id_g, id_h, id_i) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let (env_icon, env_tip) = h.env.clone();
    let (name, path) = h.repo.clone();

    rsx! {
        div { class: "main-head",
            SidebarToggle {}
            div { class: "repo-chip", title: if path.is_empty() { env_tip.clone() } else { format!("{path} · {env_tip}") },
                Icon { i: env_icon, size: 14, stroke: 1.5 }
                span { class: "nm", dir: "auto", "{name}" }
            }
            // One row that scrolls as a whole, not two that each squeeze
            // their tabs.
            div { class: "tab-row",
                TabStrip {}
                ToolTabs { id: id.clone() }
            }
            ToolAdd { id: id.clone() }
            div { class: "grow" }
            if let Some((number, url, repo)) = h.pr.clone() {
                button { class: "head-link", title: "{repo} · {url}", onclick: move |_| { let _ = open::that(&url); },
                    Icon { i: I::PullRequest, size: 13 }
                    if number > 0 { "PR #{number}" } else { "Pull request" }
                }
            }
            if h.has_cwd {
                button { class: "head-link", title: "Open the folder in Cursor / VS Code", onclick: move |_| app.open_in_ide(&id_c),
                    "IDE" Icon { i: I::ArrowUpRight, size: 12 }
                }
            }
            div { class: "menu-anchor",
                button { class: "icon-btn", title: "More", onclick: move |_| menu.set(true), Icon { i: I::More, size: 16 } }
                Dropdown { open: menu, up: false, right: true,
                    // The chat area split into widgets, this chat in one.
                    MenuItem { label: "Split right".to_string(), icon: Some(I::Columns2), onclick: move |_| { menu.set(false); app.split_pane(None, true); } }
                    MenuItem { label: "Split down".to_string(), icon: Some(I::Rows2), onclick: move |_| { menu.set(false); app.split_pane(None, false); } }
                    div { class: "menu-sep" }
                    MenuItem { label: "Rename".to_string(), icon: Some(I::Pencil), onclick: move |_| { menu.set(false); app.ui.write().modal = Some(Modal::Rename(id_d.clone())); } }
                    MenuItem { label: "Fork".to_string(), icon: Some(I::Fork), onclick: move |_| { menu.set(false); app.fork(&id_e, None); } }
                    MenuItem { label: "Open in Terminal".to_string(), icon: Some(I::Terminal), onclick: move |_| { menu.set(false); app.open_in_terminal(&id_f); } }
                    super::SubMenu { label: "Export as", icon: I::Upload,
                        for f in ExportFormat::ALL.iter().copied() {
                            MenuItem {
                                key: "{f.label()}",
                                label: f.label().to_string(),
                                onclick: {
                                    let id = id.clone();
                                    move |_| {
                                        menu.set(false);
                                        app.export(&id, f);
                                    }
                                },
                            }
                        }
                    }
                    MenuItem { label: if h.pinned { "Unpin".to_string() } else { "Pin".to_string() }, icon: Some(if h.pinned { I::PinOff } else { I::Pin }), onclick: move |_| { menu.set(false); app.toggle_pin(&id_g); } }
                    MenuItem { label: if h.archived { "Unarchive".to_string() } else { "Archive".to_string() }, icon: Some(I::Archive), onclick: move |_| { menu.set(false); app.toggle_archive(&id_i); } }
                    div { class: "menu-sep" }
                    MenuItem { label: "Delete".to_string(), icon: Some(I::Trash), danger: true, onclick: move |_| { menu.set(false); app.ui.write().modal = Some(Modal::ConfirmDelete(id_h.clone())); } }
                }
            }
        }
    }
}

/// A tool of the chat's own shown in its place, under its header.
#[component]
fn ToolLayer(id: String, tab: RightTab) -> Element {
    rsx! {
        div { class: "tool-layer",
            for k in [format!("{tab:?}-{id}")] {
                super::right::ToolBody { key: "{k}", id: id.clone(), tab, in_chat: true }
            }
        }
    }
}

/// The tools opened in chat `id`, tabs after its own: one shows in the
/// chat's place, the chat's tab shows the chat again; dragged into another
/// order; the middle button or "×" closes one.
#[component]
fn ToolTabs(id: String) -> Element {
    let tools = super::right::chat_tools(&id);
    if tools.tabs.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "tool-tabs", role: "tablist", "data-sort": "chat-tools", "data-sort-axis": "x", "data-sort-scope": "{id}",
            for t in tools.tabs.iter().copied() {
                {
                    let (icon, label, _) = super::right::tab_meta(t);
                    let on = tools.shown == Some(t);
                    let (i1, i2, i3) = (id.clone(), id.clone(), id.clone());
                    rsx! {
                        div { key: "{label}", class: if on { "ctab tool on" } else { "ctab tool" }, role: "tab", title: "{label}", "data-sort-key": "{label}",
                            onclick: move |_| super::right::open_chat_tool(&i1, t),
                            onmousedown: move |e| {
                                if e.trigger_button() == Some(MouseButton::Auxiliary) {
                                    e.prevent_default();
                                    super::right::close_chat_tool(&i2, t);
                                }
                            },
                            span { class: "ic", Icon { i: icon, size: 14, stroke: 1.5 } }
                            span { class: "t", "{label}" }
                            button { class: "x", title: "Close tab",
                                onclick: move |e| { e.stop_propagation(); super::right::close_chat_tool(&i3, t); },
                                Icon { i: I::X, size: 12 }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// "+" after a chat's tabs: a tool to open in the chat, or a file or page
/// by its name or address.
#[component]
fn ToolAdd(id: String) -> Element {
    let mut app = use_app();
    let mut open = use_signal(|| false);
    let mut q = use_signal(String::new);
    let id_q = id.clone();
    let mut go = move |_: ()| {
        let v = q.read().trim().to_string();
        open.set(false);
        q.set(String::new());
        let page = v.contains("://") || v.starts_with("localhost") || v.contains('.') && !v.contains(' ') && !v.contains('\\') && !v.contains('/');
        if page {
            app.ui.write().browser_url = if v.contains("://") { v } else { format!("http://{v}") };
            super::right::open_chat_tool(&id_q, RightTab::Browser);
        } else {
            app.ui.write().reveal_file = if v.is_empty() { None } else { Some(v) };
            super::right::open_chat_tool(&id_q, RightTab::Files);
        }
    };
    rsx! {
        div { class: "menu-anchor tool-add",
            button { class: "icon-btn", title: "New tab", onclick: move |_| open.set(true), Icon { i: I::Plus, size: 16, stroke: 1.5 } }
            Dropdown { open, up: false,
                div { class: "menu-search", style: "padding: 8px 10px 10px;",
                    Icon { i: I::Search, size: 14 }
                    input { placeholder: "Open any file, URL, …", autofocus: true, value: "{q}",
                        oninput: move |e| q.set(e.value()),
                        onkeydown: move |e| if e.key() == Key::Enter { go(()) },
                    }
                }
                for t in [RightTab::Files, RightTab::Terminal, RightTab::Browser, RightTab::Changes, RightTab::Tasks] {
                    {
                        let (i, label, _) = super::right::tab_meta(t);
                        let id = id.clone();
                        rsx! {
                            button { key: "{label}", class: "menu-item", style: "height: 32px;",
                                onclick: move |_| { open.set(false); super::right::open_chat_tool(&id, t); },
                                span { class: "muted", Icon { i, size: 15, stroke: 1.5 } }
                                span { "{label}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The side panel's toggle: one button that stays where it is whether the
/// panel is open or not (the headers under it leave room for it).
#[component]
fn PanelToggle() -> Element {
    let mut app = use_app();
    let open = use_ui(|u| u.right_open)();
    rsx! {
        button { class: if open { "icon-btn pane-toggle panel on" } else { "icon-btn pane-toggle panel" },
            title: if open { "Hide side panel (Ctrl+Shift+J)" } else { "Show side panel (Ctrl+Shift+J)" },
            onclick: move |_| {
                app.ui.write().right_open = !open;
                app.update_config(|c| c.settings.right_panel_open = !open);
            },
            Icon { i: I::PanelRight, size: 16, stroke: 1.5 }
        }
    }
}

/// The message boxes' ids, a widget each (in the widgets' order).
const INPUT_IDS: [&str; 4] = ["composer-input", "composer-input-2", "composer-input-3", "composer-input-4"];

/// The chat area split into widgets: each a chat (the one in focus as it
/// is, the others greyed a little, a first click focusing them) or a place
/// to choose one, the lines between them dragged to size them; the side
/// panel beside them all (one for all, open or shut for all), on the chat in
/// focus.
#[component]
fn PanesView(tree: Panes, active: String, sub: Option<String>) -> Element {
    let _m = crate::perf::mark("draw: widgets");
    let (right_open, panel_full, panel_at) = use_ui(|u| (u.right_open, u.panel_full, u.panel_at))();
    // A widget full screen, the others out of the way until it's out again.
    let full = use_ui(|u| u.pane_full.clone())().filter(|k| tree.has(k));
    let area = if full.is_some() { "panes-area has-full" } else { "panes-area" };
    // An empty widget pressed is in focus instead of the chat.
    let pick = use_ui(|u| u.pane_focus.clone())().filter(|k| tree.has(k));
    let chat = active.clone();
    let active = pick.clone().unwrap_or(active);
    let order = tree.keys();
    let top_right = tree.top_right();
    rsx! {
        // The side panel is one for all the widgets, shown or not for all;
        // its button sits at the window's right edge (over the panel's
        // head when it's open), as beside one chat.
        div { class: "agent-frame with-toggle",
            PanelToggle {}
            div { class: format!("agent-body panes-on{}{}", if right_open { " panel-open" } else { "" }, if right_open && panel_full { " panel-full" } else { "" }),
                style: "--panel-f: {1.0 - panel_at:.4};",
                // Always a value (an empty style leaves the last one in
                // place): the whole width with the panel shut.
                div { class: area, style: format!("flex: {:.4} 1 0;", if right_open && !panel_full { panel_at } else { 1.0 }),
                    PaneNode { node: tree.clone(), path: String::new(), active: active.clone(), sub, top_right, order, full }
                }
                // Dragged, it sizes the side panel against the widgets.
                if right_open && !panel_full {
                    div { class: "pane-line panel-line", "data-path": "panel", title: "Drag to resize" }
                }
                if right_open {
                    if pick.is_some() {
                        // An empty widget in focus: the panel's empty state.
                        div { class: "right-pane",
                            div { class: "rp-head", div { class: "grow" } }
                            div { class: "rp-body", div { class: "rp-empty", "Choose a chat to see its details here." } }
                        }
                    } else {
                        // Keyed by the chat in focus: its own panel, as when
                        // it's shown alone.
                        for k in [chat.clone()] {
                            RightPane { key: "{k}", id: k.clone() }
                        }
                    }
                }
            }
        }
    }
}

/// One part of the split: a split in two (sides and the line between), or
/// a widget.
#[component]
fn PaneNode(node: Panes, path: String, active: String, sub: Option<String>, top_right: Option<String>, order: Vec<String>, full: Option<String>) -> Element {
    match node {
        Panes::Split { across, at, a, b } => rsx! {
            div { class: if across { "pane-split across" } else { "pane-split stacked" },
                div { class: "pane-slot", style: "flex: {at:.4} 1 0;",
                    PaneNode { node: *a, path: format!("{path}a"), active: active.clone(), sub: sub.clone(), top_right: top_right.clone(), order: order.clone(), full: full.clone() }
                }
                div { class: "pane-line", "data-path": "{path}", title: "Drag to resize" }
                div { class: "pane-slot", style: "flex: {1.0 - at:.4} 1 0;",
                    PaneNode { node: *b, path: format!("{path}b"), active, sub, top_right, order, full }
                }
            }
        },
        Panes::Chat(id) => {
            let i = order.iter().position(|k| *k == id).unwrap_or(0);
            let on = active == id;
            let is_full = full.as_deref() == Some(id.as_str());
            // In a one-item list, so its key counts: another chat in this
            // widget is a new widget (nothing of the last chat's kept).
            rsx! {
                for k in [id.clone()] {
                    ChatWidget { key: "{k}", id: k.clone(), active: on, first: i == 0, top_right: top_right.as_deref() == Some(k.as_str()) || is_full, input_id: INPUT_IDS[i.min(3)], sub: sub.clone().filter(|_| on), full: is_full }
                }
            }
        }
        Panes::Pick(n) => {
            let key = format!("pick:{n}");
            let i = order.iter().position(|k| *k == key).unwrap_or(0);
            rsx! {
                PickWidget { key: "{key}", pick: key.clone(), active: active == key, first: i == 0, top_right: top_right.as_deref() == Some(key.as_str()) }
            }
        }
    }
}

/// A chat in a widget: its header, then the chat itself.
#[component]
fn ChatWidget(id: String, active: bool, first: bool, top_right: bool, input_id: &'static str, sub: Option<String>, full: bool) -> Element {
    let _m = crate::perf::mark("draw: widget");
    let tool = super::right::chat_tools(&id).shown;
    // Not in focus: greyed a little (`dim`), a first press focusing it.
    let cls = format!(
        "pane chat-col{}{}{}{}{}",
        if active { " active" } else { " preview dim" },
        if first { " first" } else { "" },
        if top_right { " top-right" } else { "" },
        if tool.is_some() { " tool-on" } else { "" },
        if full { " full" } else { "" },
    );
    rsx! {
        div { class: "{cls}", "data-session": "{id}", "data-pane": "{id}",
            WidgetHeader { id: id.clone(), full }
            ChatColumn { id: id.clone(), input_id }
            if let Some(st) = sub.filter(|_| tool.is_none()) {
                div { key: "{st}", class: "sub-layer",
                    super::tasks::SubagentTranscript { session_id: id.clone(), tool_id: st }
                }
            }
            if let Some(t) = tool {
                ToolLayer { id: id.clone(), tab: t }
            }
        }
    }
}

/// What a widget's "⋯" menu does to the split: split it right or down,
/// swap it with its neighbour, show its chat alone (a chat), close it.
#[component]
fn WidgetMenuItems(pane: String, chat: bool, menu: Signal<bool>) -> Element {
    let app = use_app();
    let mut menu = menu;
    let full = app.panes.read().as_ref().is_some_and(|p| p.count() >= crate::state::MAX_PANES);
    let (a, b, c, d, e) = (pane.clone(), pane.clone(), pane.clone(), pane.clone(), pane.clone());
    rsx! {
        MenuItem { label: "Split right".to_string(), icon: Some(I::Columns2), disabled: full, onclick: move |_| { menu.set(false); app.split_pane(Some(&a), true); } }
        MenuItem { label: "Split down".to_string(), icon: Some(I::Rows2), disabled: full, onclick: move |_| { menu.set(false); app.split_pane(Some(&b), false); } }
        MenuItem { label: "Swap places".to_string(), icon: Some(I::Swap), onclick: move |_| { menu.set(false); app.swap_pane(&c); } }
        if chat {
            MenuItem { label: "Show this chat alone".to_string(), icon: Some(I::AppWindow), onclick: move |_| {
                menu.set(false);
                let mut app = app;
                app.panes.set(None);
                app.open_session(&d);
            } }
        }
        MenuItem { label: "Close widget".to_string(), icon: Some(I::X), onclick: move |_| { menu.set(false); app.close_pane(&e); } }
    }
}

/// A widget's header: its chat's tab (right-click for the tab's menu,
/// double-click to rename), the tools opened in it and "+", full screen
/// and the "⋯" menu for the widget and the chat.
#[component]
fn WidgetHeader(id: String, full: bool) -> Element {
    let _m = crate::perf::mark("draw: widget header");
    let mut app = use_app();
    let id_m = id.clone();
    let info = use_memo(move || app.sessions.read().iter().find(|s| s.id == id_m).map(|s| (s.title.clone(), s.agent.clone(), s.pinned, s.archived)));
    let running = app.is_active(&id);
    let (title, agent, pinned, archived) = info().unwrap_or_else(|| ("Agent".into(), lary_core::AgentKind::ClaudeCode, false, false));
    let menu = use_signal(|| false);
    let (i1, i2, i3, i4, i5, i6, i7) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let (i8, i9) = (id.clone(), id.clone());
    let tool_shown = super::right::chat_tools(&id).shown.is_some();
    rsx! {
        div { class: "main-head pane-head split-head",
            div { class: "tab-row",
            div { class: if tool_shown { "ctab" } else { "ctab on" }, role: "tab", title: "{agent.display_name()} · {title}",
                "data-ctx": "tab",
                onclick: move |_| super::right::show_chat(&i8),
                "data-drag-session": "{id}",
                "data-drag-title": "{title}",
                ondoubleclick: move |_| app.ui.write().modal = Some(Modal::Rename(i1.clone())),
                oncontextmenu: move |e| {
                    e.prevent_default();
                    let c = e.client_coordinates();
                    app.ui.write().tab_ctx = Some(TabCtx { view: View::Agent(i2.clone()), x: c.x, y: c.y });
                },
                span { class: "ic",
                    if running { super::loaders::Orbit { size: 14 } } else { AgentGlyph { kind: agent.clone() } }
                }
                span { class: "t", dir: "auto", "{title}" }
            }
            ToolTabs { id: id.clone() }
            }
            ToolAdd { id: i9 }
            div { class: "grow" }
            button { class: "icon-btn", title: if full { "Exit full screen" } else { "Full screen" },
                onclick: {
                    let id = id.clone();
                    move |_| {
                        app.ui.write().pane_full = if full { None } else { Some(id.clone()) };
                        // Full screen, it's the one in focus.
                        if !full {
                            app.ui.write().pane_focus = None;
                            app.open_session(&id);
                        }
                    }
                },
                Icon { i: if full { I::Minimize2 } else { I::Maximize2 }, size: 15, stroke: 1.5 }
            }
            div { class: "menu-anchor",
                button { class: "icon-btn", title: "Widget and chat", onclick: { let mut menu = menu; move |_| menu.set(true) }, Icon { i: I::More, size: 16 } }
                Dropdown { open: menu, up: false, right: true,
                    WidgetMenuItems { pane: id.clone(), chat: true, menu }
                    div { class: "menu-sep" }
                    MenuItem { label: "Rename".to_string(), icon: Some(I::Pencil), onclick: { let mut menu = menu; move |_| { menu.set(false); app.ui.write().modal = Some(Modal::Rename(i3.clone())); } } }
                    MenuItem { label: "Fork".to_string(), icon: Some(I::Fork), onclick: { let mut menu = menu; move |_| { menu.set(false); app.fork(&i4, None); } } }
                    MenuItem { label: if pinned { "Unpin".to_string() } else { "Pin".to_string() }, icon: Some(if pinned { I::PinOff } else { I::Pin }), onclick: { let mut menu = menu; move |_| { menu.set(false); app.toggle_pin(&i5); } } }
                    MenuItem { label: if archived { "Unarchive".to_string() } else { "Archive".to_string() }, icon: Some(I::Archive), onclick: { let mut menu = menu; move |_| { menu.set(false); app.toggle_archive(&i6); } } }
                    MenuItem { label: "Delete".to_string(), icon: Some(I::Trash), danger: true, onclick: { let mut menu = menu; move |_| { menu.set(false); app.ui.write().modal = Some(Modal::ConfirmDelete(i7.clone())); } } }
                }
            }
        }
    }
}

/// A widget waiting for its chat: the recent ones not on screen, one click
/// each; its "⋯" menu splits or closes it.
#[component]
fn PickWidget(pick: String, active: bool, first: bool, top_right: bool) -> Element {
    let app = use_app();
    let shown = app.panes.read().as_ref().map(|p| p.chats()).unwrap_or_default();
    let recent: Vec<lary_core::SessionSummary> = app.sessions.read().iter().filter(|s| !s.archived && !shown.contains(&s.id)).take(9).cloned().collect();
    let menu = use_signal(|| false);
    rsx! {
        // Greyed like a chat not in focus until pressed (its list clicks at
        // once); in focus, a chat opened from the sidebar comes here.
        div { class: format!("pane pick{}{}{}", if active { " active" } else { " dim" }, if first { " first" } else { "" }, if top_right { " top-right" } else { "" }), "data-pane": "{pick}",
            div { class: "main-head pane-head split-head",
                span { class: "pick-title", "Choose a chat" }
                div { class: "grow" }
                div { class: "menu-anchor",
                    button { class: "icon-btn", title: "Widget", onclick: { let mut menu = menu; move |_| menu.set(true) }, Icon { i: I::More, size: 16 } }
                    Dropdown { open: menu, up: false, right: true,
                        WidgetMenuItems { pane: pick.clone(), chat: false, menu }
                    }
                }
            }
            div { class: "pick-body",
                if recent.is_empty() {
                    div { class: "pick-empty", "No other chats yet" }
                }
                for s in recent {
                    {
                        let (k, sid) = (pick.clone(), s.id.clone());
                        rsx! {
                            button { key: "{s.id}", class: "pick-row", onclick: move |_| app.fill_pane(&k, &sid),
                                span { class: "ic", AgentGlyph { kind: s.agent.clone() } }
                                span { class: "t ellipsis", dir: "auto", "{s.title}" }
                                span { class: "when", "{crate::state::rel_time(s.updated_at)}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ tabs

fn tab_key(v: &View) -> String {
    match v {
        View::Agent(id) => id.clone(),
        View::Subagent { session, tool } => format!("{session}:{tool}"),
        _ => String::new(),
    }
}

/// The window's tabs: the session's own tab, then the subagent chats opened
/// from it (single-click opens a preview tab, double-click keeps it).
#[component]
pub fn TabStrip() -> Element {
    let _m = crate::perf::mark("draw: tab strip");
    let app = use_app();
    let tabs = app.window_tabs();
    let view = app.view.read().clone();
    // One of the chat's own tools shown instead.
    let tool_shown = view.session_id().is_some_and(|id| super::right::chat_tools(id).shown.is_some());
    let active = tabs.iter().position(|t| t.view == view);
    use_effect(use_reactive!(|active| {
        if active.is_some() {
            document::eval("requestAnimationFrame(() => document.querySelector('.tab-strip .ctab.on')?.scrollIntoView({block: 'nearest', inline: 'nearest'}))");
        }
    }));
    rsx! {
        div { class: "tab-strip", "data-drop": "tabstrip", role: "tablist",
            onwheel: move |e| {
                // Vertical wheel scrolls the strip sideways.
                let dy = e.delta().strip_units().y;
                if dy != 0.0 {
                    document::eval(&format!("document.querySelector('.tab-strip')?.scrollBy({{left: {dy}}})"));
                }
            },
            for t in tabs {
                ChatTabChip { key: "{tab_key(&t.view)}", active: t.view == view && !tool_shown, tab: t }
            }
        }
    }
}

#[component]
fn ChatTabChip(tab: ChatTab, active: bool) -> Element {
    let _m = crate::perf::mark("draw: tab");
    let mut app = use_app();
    let sid = tab.view.session_id().unwrap_or("").to_string();
    let sid_m = sid.clone();
    let summary = use_memo(move || app.sessions.read().iter().find(|s| s.id == sid_m).map(|s| (s.title.clone(), s.agent.clone(), s.unread)));
    // A subagent's tab: named by its task ("Audit the docs", as the agent
    // described it), the kind of agent after it in the tip; working only while
    // that subagent does, not while its chat goes on.
    let sub_info = match &tab.view {
        // Read subscribing: the tab follows the subagent finishing.
        View::Subagent { session, tool } => Some(
            app.session_sig(session)
                .and_then(|sig| {
                    let s = sig.read();
                    let found = s.messages.iter().flat_map(|m| m.tool_calls()).find(|t| &t.id == tool).map(|t| {
                        let task = t.input["description"].as_str().map(str::trim).filter(|d| !d.is_empty()).map(String::from).or_else(|| t.title.clone()).filter(|d| !d.is_empty());
                        (task, t.agent_name.clone(), matches!(t.status, lary_core::ToolStatus::Running | lary_core::ToolStatus::Pending))
                    });
                    found
                })
                .unwrap_or((None, None, false)),
        ),
        _ => None,
    };
    let running = match &sub_info {
        Some((_, _, working)) => *working,
        None => app.is_active(&sid),
    };
    let sub = sub_info.as_ref().map(|(task, kind, _)| task.clone().or_else(|| kind.clone()).unwrap_or_else(|| "Subagent".into()));
    let sub_kind = sub_info.as_ref().and_then(|(task, kind, _)| kind.clone().filter(|_| task.is_some()));
    let (title, agent, unread) = summary().unwrap_or_else(|| ("Agent".into(), lary_core::AgentKind::ClaudeCode, false));
    let label = sub.clone().unwrap_or_else(|| title.clone());
    let tip = match &sub {
        Some(s) => format!("{s} · {} of {title}{}", sub_kind.as_deref().unwrap_or("subagent"), if tab.preview { "\nPreview — double-click to keep open" } else { "" }),
        None => format!("{} · {title}", agent.display_name()),
    };
    let preview = tab.preview;
    let sub_tab = sub.is_some();
    let (v1, v2, v3, v4, v5) = (tab.view.clone(), tab.view.clone(), tab.view.clone(), tab.view.clone(), tab.view.clone());
    let mut cls = String::from("ctab");
    if active {
        cls.push_str(" on");
    }
    if preview {
        cls.push_str(" preview");
    }
    if unread && !active {
        cls.push_str(" unread");
    }
    rsx! {
        div {
            class: "{cls}",
            role: "tab",
            title: "{tip}",
            "data-ctx": "tab",
            "data-drag-session": if sub.is_none() { "{sid}" } else { "" },
            "data-drag-title": "{label}",
            onclick: move |_| {
                // One of its tools shown: the chat (or subagent) again.
                if let Some(id) = v1.session_id() {
                    super::right::show_chat(id);
                }
                app.navigate(v1.clone());
            },
            ondoubleclick: move |_| {
                if preview {
                    app.keep_tab(&v2);
                } else if let View::Agent(id) = &v2 {
                    app.ui.write().modal = Some(Modal::Rename(id.clone()));
                }
            },
            onmousedown: move |e| {
                if e.trigger_button() == Some(MouseButton::Auxiliary) && sub_tab {
                    e.prevent_default();
                    app.close_tab(&v3);
                }
            },
            oncontextmenu: move |e| {
                e.prevent_default();
                let c = e.client_coordinates();
                app.ui.write().tab_ctx = Some(TabCtx { view: v4.clone(), x: c.x, y: c.y });
            },
            span { class: "ic",
                if running {
                    super::loaders::Orbit { size: 14 }
                } else if sub.is_some() {
                    Icon { i: I::Orbit, size: 14, stroke: 1.5 }
                } else {
                    AgentGlyph { kind: agent }
                }
            }
            span { class: "t", dir: "auto", "{label}" }
            // The session's own tab stays; only subagent tabs close.
            if sub_tab {
                button { class: "x", title: "Close (Ctrl+W)",
                    onclick: move |e| {
                        e.stop_propagation();
                        app.close_tab(&v5);
                    },
                    Icon { i: I::X, size: 12, stroke: 1.8 }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ drop targets

/// Where a chat dragged from the sidebar or a tab will land, shown while
/// one is dragged over the window. Nothing to aim at: the drag engine reads
/// where the pointer is (an edge: side by side; near a composer: attach as
/// context; elsewhere: open here) and lights up that area.
#[component]
pub fn DropZones(target: Option<String>) -> Element {
    let app = use_app();
    let dragged = app.drag.read().clone();
    let Some(dragged) = dragged else { return rsx! {} };
    if target.as_deref() == Some(dragged.as_str()) {
        return rsx! {};
    }
    let t = target.clone().unwrap_or_default();
    let here = if target.is_some() { "Open here" } else { "Open this chat" };
    let context = if dragged.starts_with("page:") {
        "Attach the page as context"
    } else if target.is_some() {
        "Attach as context"
    } else {
        "Start a new agent with it"
    };
    rsx! {
        div { class: if target.is_some() { "drop-overlay can-split" } else { "drop-overlay" }, "data-drop-target": "{t}",
            div { class: "drop-preview p-left", span { class: "drop-label", Icon { i: I::Columns, size: 14, stroke: 1.6 } "Open side by side" } }
            div { class: "drop-preview p-right", span { class: "drop-label", Icon { i: I::Columns, size: 14, stroke: 1.6 } "Open side by side" } }
            div { class: "drop-preview p-here", span { class: "drop-label", Icon { i: I::AppWindow, size: 14, stroke: 1.6 } "{here}" } }
            div { class: "drop-preview p-context", span { class: "drop-label", Icon { i: I::Link, size: 14, stroke: 1.6 } "{context}" } }
        }
    }
}

// ------------------------------------------------------------------ subagent tab

/// Background-task chips, then "Changes +N -M" and "Commit & Push ▾": pills
/// of the one row above the message box (the composer lays it out).
#[component]
pub fn DockPills(id: String, card: Signal<Option<super::tasks::DockCard>>) -> Element {
    let app = use_app();
    let mut menu = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut nonce = use_signal(|| 0u32);
    let id_m = id.clone();
    let info = use_memo(move || app.with_session(&id_m, |s| (s.cwd(), change_key(s), s.title.clone())));
    let running = app.is_active(&id);
    let (cwd, ck, title) = info().unwrap_or_default();
    let cwd2 = cwd.clone();
    let stats = use_resource(use_reactive!(|cwd2, ck, running| {
        let _ = (ck, running, nonce());
        async move {
            let c = cwd2?;
            tokio::task::spawn_blocking(move || {
                let p = Path::new(&c);
                if !git::is_repo(p) {
                    return None;
                }
                let st = git::status(p).ok()?;
                let (a, r) = st.totals();
                Some((st.files.len(), a, r))
            })
            .await
            .ok()
            .flatten()
        }
    }));
    let id_f = id.clone();
    let fallback = use_memo(move || {
        let _ = info();
        app.peek_session(&id_f, |s| s.diff_stats()).unwrap_or_default()
    });
    let id_t = id.clone();
    let tasks = use_memo(move || app.is_active(&id_t) && app.with_session(&id_t, |s| super::tasks::has_live(&s.messages)).unwrap_or(false));
    if info().is_none() {
        return rsx! {};
    }
    let git_stats = stats.read().clone().flatten();
    let (files, added, removed) = match git_stats {
        Some(g) => g,
        None => {
            let (a, r, f) = fallback();
            (f, a, r)
        }
    };
    // Changes and Commit wait for the agent; its background work shows
    // while it runs.
    let show_changes = files > 0 && !running;
    if !show_changes && !tasks() {
        return rsx! {};
    }
    let in_git = git_stats.is_some();
    let id_s = id.clone();
    let run = move |what: &'static str| {
        let Some(c) = cwd.clone() else { return };
        let t = title.clone();
        let body = app.peek_session(&id_s, |s| s.last_assistant_text().unwrap_or_default()).unwrap_or_default();
        busy.set(true);
        menu.set(false);
        spawn(async move {
            let r = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
                let p = Path::new(&c);
                let msg = commit_message(&t, &body);
                match what {
                    "commit" => git::commit(p, &msg, true),
                    "push" => {
                        git::commit(p, &msg, true)?;
                        git::push(p)
                    }
                    _ => {
                        let branch = git::current_branch(p).unwrap_or_default();
                        if branch == git::default_branch(p) {
                            git::checkout_new_branch(p, &format!("lary/{}", git::branch_slug(&t)))?;
                        }
                        git::commit(p, &msg, true)?;
                        git::push(p)?;
                        git::create_pr(p, &t, &format!("{body}\n\n— Created with Lary"), false)
                    }
                }
            })
            .await;
            busy.set(false);
            match r {
                Ok(Ok(out)) => app.toast(out.lines().last().unwrap_or("Done").to_string()),
                Ok(Err(e)) => app.toast_err(e.to_string()),
                Err(e) => app.toast_err(e.to_string()),
            }
            nonce += 1;
        });
    };
    let mut run2 = run.clone();
    let mut run3 = run.clone();
    let mut run4 = run.clone();
    let mut run = run;
    rsx! {
                super::tasks::BackgroundChips { session_id: id.clone(), card }
                if show_changes {
                    button { class: "pill-btn dock-git", onclick: move |_| open_tool(app, RightTab::Changes),
                        "Changes"
                        span { class: "add num", "+{added}" }
                        span { class: "del num", "-{removed}" }
                    }
                    if in_git {
                        div { class: "menu-anchor dock-git",
                            div { class: "pill-btn split-btn",
                                button { class: "main", disabled: busy(), onclick: move |_| run("push"),
                                    if busy() { "Working…" } else { "Commit & Push" }
                                }
                                button { class: "chev", onclick: move |_| menu.set(true),
                                    Icon { i: I::ChevronDown, size: 12 }
                                }
                            }
                            Dropdown { open: menu, up: true,
                                MenuItem { label: "Commit".to_string(), icon: Some(I::CommitV), onclick: move |_| run2("commit") }
                                MenuItem { label: "Commit & Push".to_string(), icon: Some(I::CloudUpload), onclick: move |_| run3("push") }
                                MenuItem { label: "Create Pull Request".to_string(), icon: Some(I::PullRequest), onclick: move |_| run4("pr") }
                            }
                        }
                    }
                }
    }
}

#[cfg(test)]
mod tests {
    use super::commit_message;

    #[test]
    fn commit_message_has_subject_and_summary_body() {
        let msg = commit_message("Add multiply to calc.py", "Added **multiply(a, b)**.\n\n```py\ndef multiply(a, b): ...\n```\n\nRan `pytest`: all green.\n");
        assert_eq!(msg, "Add multiply to calc.py\n\nAdded multiply(a, b).\n\nRan pytest: all green.");
    }

    #[test]
    fn commit_message_caps_the_subject() {
        let msg = commit_message(&"x".repeat(100), "");
        assert_eq!(msg.chars().count(), 72);
        assert!(msg.ends_with('…'));
        assert_eq!(commit_message("", ""), "Update from Lary agent");
    }
}
