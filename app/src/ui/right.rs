//! Review pane: Changes (git diff, commit, PR), Browser, Terminal, Files.

use std::path::{Path, PathBuf};

use std::collections::HashMap;

use dioxus::prelude::*;
use lary_agents::git::{self, FileStatus, PullRequest, RepoStatus};
use lary_core::{lsf::short_path, Environment, FileDiff};

use super::{Dropdown, MenuItem};
use crate::icons::{Icon, I};
use crate::state::{use_app, RightTab};

pub(crate) fn tab_meta(t: RightTab) -> (I, &'static str, &'static str) {
    match t {
        RightTab::Home => (I::PanelRight, "New Tab", ""),
        RightTab::Changes => (I::Diff, "Changes", "Ctrl+E"),
        RightTab::Browser => (I::Globe, "Browser", "Ctrl+Shift+B"),
        RightTab::Terminal => (I::Terminal, "Terminal", "Ctrl+J"),
        RightTab::Files => (I::Files, "File", "Ctrl+G"),
        RightTab::Tasks => (I::Workflow, "Background Tasks", ""),
    }
}

/// A chat's own tools (Changes, Browser, …): tabs in its row after its own,
/// and the one shown in the chat's place (none: the chat).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChatTools {
    #[serde(default)]
    pub tabs: Vec<RightTab>,
    #[serde(default)]
    pub shown: Option<RightTab>,
}

/// Every chat's tools as changed this run (the rest as kept, read when
/// first shown).
pub static CHAT_TOOLS: GlobalSignal<HashMap<String, ChatTools>> = Signal::global(HashMap::new);

/// Chat `id`'s tools (re-rendering the caller when they change).
pub fn chat_tools(id: &str) -> ChatTools {
    if let Some(t) = CHAT_TOOLS.read().get(id) {
        return t.clone();
    }
    crate::keep::value(id, "tools").unwrap_or_default()
}

/// Change chat `id`'s tools; kept with the chat.
pub fn update_chat_tools(id: &str, f: impl FnOnce(&mut ChatTools)) {
    let mut t = CHAT_TOOLS.peek().get(id).cloned().unwrap_or_else(|| crate::keep::value(id, "tools").unwrap_or_default());
    let before = t.clone();
    f(&mut t);
    if t.shown.is_some_and(|s| !t.tabs.contains(&s)) {
        t.shown = None;
    }
    if t != before {
        crate::keep::set_value(id, "tools", &(!t.tabs.is_empty()).then_some(&t));
        CHAT_TOOLS.write().insert(id.to_string(), t);
    }
}

/// Open tool `tab` in chat `id` (a tab of its own, if it has none) and show it.
pub fn open_chat_tool(id: &str, tab: RightTab) {
    update_chat_tools(id, |t| {
        if !t.tabs.contains(&tab) {
            t.tabs.push(tab);
        }
        t.shown = Some(tab);
    });
}

/// Close chat `id`'s tool `tab`; shown, its neighbour shows (or the chat).
pub fn close_chat_tool(id: &str, tab: RightTab) {
    update_chat_tools(id, |t| {
        let Some(i) = t.tabs.iter().position(|x| *x == tab) else { return };
        t.tabs.remove(i);
        if t.shown == Some(tab) {
            t.shown = t.tabs.get(i).or_else(|| i.checked_sub(1).and_then(|j| t.tabs.get(j))).copied();
        }
    });
}

/// Chat `id` itself shows again (not one of its tools).
pub fn show_chat(id: &str) {
    update_chat_tools(id, |t| t.shown = None);
}

/// The side panel beside the chat: its tabs and the tool shown; full
/// screen, over the whole chat area until it's out again.
#[component]
pub fn RightPane(id: String) -> Element {
    let _m = crate::perf::mark("draw: side panel");
    let mut app = use_app();
    let full = crate::state::use_ui(|u| u.panel_full)();
    rsx! {
        div { class: "right-pane",
            div { class: "rp-head",
                PanelTabs { id: id.clone() }
                div { class: "grow" }
                button { class: "icon-btn", title: if full { "Exit full screen" } else { "Full screen" },
                    onclick: move |_| app.ui.write().panel_full = !full,
                    Icon { i: if full { I::Minimize2 } else { I::Maximize2 }, size: 15, stroke: 1.5 }
                }
            }
            div { class: "rp-body",
                PanelBody { id: id.clone() }
            }
        }
    }
}

/// The side panel's tabs and its "+".
#[component]
pub fn PanelTabs(id: String) -> Element {
    let mut app = use_app();
    let mut plus = use_signal(|| false);
    let mut q = use_signal(String::new);
    let tab = crate::state::use_ui(|u| u.right_tab)();
    let tabs = crate::state::use_ui(|u| u.right_tabs.clone())();
    // The tab shown is in view in its row, however many there are.
    let n_tabs = tabs.len();
    use_effect(use_reactive!(|tab, n_tabs| {
        let _ = (tab, n_tabs);
        document::eval("requestAnimationFrame(() => document.querySelector('.rp-tabs .rp-tab.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }))");
    }));
    let _ = &id;
    let mut open_q = move |_: ()| {
        let v = q.read().trim().to_string();
        plus.set(false);
        q.set(String::new());
        let mut ui = app.ui.write();
        if v.contains("://") || v.starts_with("localhost") || v.contains('.') && !v.contains(' ') && !v.contains('\\') && !v.contains('/') {
            ui.browser_url = if v.contains("://") { v } else { format!("http://{v}") };
            ui.open_panel(RightTab::Browser, false);
        } else {
            ui.reveal_file = if v.is_empty() { None } else { Some(v) };
            ui.open_panel(RightTab::Files, false);
        }
    };
    rsx! {
                div { class: "rp-tabs", role: "tablist", "data-sort": "panel-tabs", "data-sort-axis": "x",
                    for t in tabs {
                        {
                            let (ticon, ttitle, _) = tab_meta(t.tab);
                            let mut cls = String::from("rp-tab");
                            if t.tab == tab {
                                cls.push_str(" active");
                            }
                            if t.preview {
                                cls.push_str(" preview");
                            }
                            let kind = t.tab;
                            // The Browser tab drags into a chat as the page it shows.
                            let (drag, drag_title) = match kind {
                                RightTab::Browser => {
                                    let st = crate::browser_host::STATE();
                                    match st.active.and_then(|id| st.tabs.iter().find(|t| t.id == id)) {
                                        Some(p) if !crate::browser_host::is_blank(&p.url) => ("page:active".to_string(), tab_label(p)),
                                        _ => (String::new(), String::new()),
                                    }
                                }
                                _ => (String::new(), String::new()),
                            };
                            rsx! {
                                span {
                                    key: "{ttitle}",
                                    class: "{cls}",
                                    role: "tab",
                                    "data-sort-key": "{ttitle}",
                                    "data-drag-session": "{drag}",
                                    "data-drag-title": "{drag_title}",
                                    title: if t.preview { "{ttitle} · Preview — double-click to keep open" } else { "{ttitle}" },
                                    onclick: move |_| app.ui.write().right_tab = kind,
                                    ondoubleclick: move |_| app.ui.write().keep_panel(kind),
                                    onmousedown: move |e| {
                                        if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                            e.prevent_default();
                                            app.ui.write().close_panel(kind);
                                        }
                                    },
                                    Icon { i: ticon, size: 14, stroke: 1.5 }
                                    span { class: "t", "{ttitle}" }
                                    button { class: "icon-btn sm x", title: "Close tab",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            app.ui.write().close_panel(kind);
                                        },
                                        Icon { i: I::X, size: 12 }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "menu-anchor",
                    button { class: "icon-btn", title: "New tab", onclick: move |_| plus.set(true), Icon { i: I::Plus, size: 16, stroke: 1.5 } }
                    super::Dropdown { open: plus, up: false,
                        div { class: "menu-search", style: "padding: 8px 10px 10px;",
                            Icon { i: I::Search, size: 14 }
                            input { placeholder: "Open any file, URL, …", autofocus: true, value: "{q}",
                                oninput: move |e| q.set(e.value()),
                                onkeydown: move |e| if e.key() == Key::Enter { open_q(()) },
                            }
                        }
                        for t in [RightTab::Files, RightTab::Terminal, RightTab::Browser, RightTab::Changes, RightTab::Tasks] {
                            {
                                let (i, label, kb) = tab_meta(t);
                                rsx! {
                                    button { key: "{label}", class: "menu-item", style: "height: 32px;",
                                        onclick: move |_| { plus.set(false); app.ui.write().open_panel(t, false); },
                                        span { class: "muted", Icon { i, size: 15, stroke: 1.5 } }
                                        span { "{label}" }
                                        span { class: "kb", {crate::platform::keys(kb)} }
                                    }
                                }
                            }
                        }
                    }
                }
    }
}

/// The side panel's tool shown (its tab); one its chat shows in its own
/// place already says so (a tool shows in one place at a time).
#[component]
pub fn PanelBody(id: String) -> Element {
    let tab = crate::state::use_ui(|u| u.right_tab)();
    if tab != RightTab::Home && chat_tools(&id).shown == Some(tab) {
        let (icon, label, _) = tab_meta(tab);
        return rsx! {
            div { class: "rp-empty",
                Icon { i: icon, size: 22 }
                "{label} shows in the chat."
                button { class: "ghost-btn", onclick: move |_| show_chat(&id), "Show it here" }
            }
        };
    }
    rsx! { ToolBody { id, tab } }
}

/// A tool for chat `id`: in the side panel, or in the chat's own place
/// (`in_chat`).
#[component]
pub fn ToolBody(id: String, tab: RightTab, #[props(default)] in_chat: bool) -> Element {
    let _m = crate::perf::mark("draw: panel tool");
    let mut app = use_app();
    let cwd = use_memo(use_reactive!(|id| app.with_session(&id, |s| s.cwd()).flatten()))();
    // The browser is one surface: in a chat not in focus, its pages show
    // once it is (pressing it focuses it).
    let elsewhere = in_chat && tab == RightTab::Browser && app.current_id().as_deref() != Some(id.as_str());
    if elsewhere {
        return rsx! {
            div { class: "rp-empty", Icon { i: I::Globe, size: 22 } "This chat's pages show while it's in focus." }
        };
    }
    rsx! {
                match tab {
                    RightTab::Home => rsx! {
                        div { class: "rp-empty",
                            div { style: "display: grid; grid-template-columns: 150px 150px; gap: 14px;",
                                for t in [RightTab::Changes, RightTab::Browser, RightTab::Terminal, RightTab::Files, RightTab::Tasks] {
                                    {
                                        let (i, label, _) = tab_meta(t);
                                        rsx! {
                                            button { key: "{label}", class: "tile",
                                                style: "height: 120px; border: 1px solid var(--border); border-radius: var(--r-lg); background: var(--card-2); display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; color: var(--fg-2); font-size: var(--ui-md);",
                                                onclick: {
                                                    let id = id.clone();
                                                    move |_| if in_chat { open_chat_tool(&id, t) } else { app.ui.write().open_panel(t, false) }
                                                },
                                                Icon { i, size: 18, stroke: 1.5 }
                                                "{label}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    RightTab::Changes => rsx! { ChangesTab { key: "c-{id}", id: id.clone(), cwd: cwd.clone() } },
                    RightTab::Browser => rsx! { BrowserTab {} },
                    RightTab::Terminal => rsx! { super::terminal::TerminalPanel { key: "t-{id}", session_id: id.clone(), cwd: cwd.clone() } },
                    RightTab::Files => rsx! { super::files::FilesPanel { key: "f-{id}", session_id: id.clone(), cwd: cwd.clone() } },
                    RightTab::Tasks => rsx! { super::tasks::TasksPanel { key: "k-{id}", session_id: id.clone() } },
                }
    }
}

// ----------------------------------------------------------------- changes

#[derive(Clone, PartialEq)]
struct GitState {
    is_repo: bool,
    status: RepoStatus,
    pr: Option<PullRequest>,
    base: String,
}

#[component]
fn ChangesTab(id: String, cwd: Option<String>) -> Element {
    let _m = crate::perf::mark("draw: changes");
    let app = use_app();
    let mut nonce = use_signal(|| 0u32);
    // Local Changes or Agent Edits, and the commit message, kept per chat.
    let mut view_agent = crate::keep::use_kept(&id, "changes.agent", || false);
    let mut commit_msg = crate::keep::use_kept(&id, "changes.commit", String::new);
    let mut busy = use_signal(|| false);
    let mut show_menu = use_signal(|| false);
    // Live: the folder's git state is looked at every two seconds while the
    // tab is open, and read again when it changed (files, staging, branch).
    let cwd_w = cwd.clone();
    use_future(move || {
        let cwd = cwd_w.clone();
        async move {
            let Some(c) = cwd else { return };
            let look = move || {
                let c2 = c.clone();
                async move { tokio::task::spawn_blocking(move || git::fingerprint(std::path::Path::new(&c2))).await.ok().flatten() }
            };
            // As it is when the tab opens (what's shown was read then too).
            let mut last = look().await;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let now = look().await;
                if now.is_some() && now != last {
                    nonce += 1;
                    last = now;
                }
            }
        }
    });
    // Only what this tab shows, memoized: streaming text never re-renders it.
    let id_m = id.clone();
    let meta = use_memo(move || {
        app.with_session(&id_m, |s| {
            let wt = match &s.environment {
                Environment::Worktree { branch, base, .. } => Some((branch.clone(), base.clone())),
                _ => None,
            };
            (super::chat::change_key(s), s.title.clone(), wt, s.workspace.as_ref().map(|w| w.path.clone()))
        })
    });
    let running = app.generating(&id);
    let ck = meta().map(|m| m.0).unwrap_or(0);
    let cwd2 = cwd.clone();
    // Re-read git when the agent changed files, finished, or on refresh.
    let git_state = use_resource(use_reactive!(|cwd2, ck, running| {
        let _ = (ck, running, nonce());
        async move {
            let Some(c) = cwd2 else { return None };
            let key = format!("git:{c}");
            let read = tokio::task::spawn_blocking(move || {
                let p = PathBuf::from(&c);
                if !git::is_repo(&p) {
                    return Some(GitState { is_repo: false, status: RepoStatus::default(), pr: None, base: String::new() });
                }
                let status = git::status(&p).unwrap_or_default();
                let pr = git::current_pr(&p);
                let base = git::default_branch(&p);
                Some(GitState { is_repo: true, status, pr, base })
            })
            .await
            .ok()
            .flatten();
            if let Some(g) = &read {
                crate::keep::remember(key, g.clone());
            }
            read
        }
    }));

    let (id_d, cwd_d) = (id.clone(), cwd.clone());
    let agent_diffs = use_memo(move || {
        let _ = meta();
        app.peek_session(&id_d, |s| agent_diffs_of(s, cwd_d.as_deref())).unwrap_or_default()
    });
    let Some((_, title, worktree, repo_root)) = meta() else { return rsx! {} };
    // Used when the message box is left empty.
    let title_default = super::chat::commit_message(&title, &app.peek_session(&id, |s| s.last_assistant_text().unwrap_or_default()).unwrap_or_default());
    let subject_hint = title_default.lines().next().unwrap_or("").to_string();
    let agent_diffs = agent_diffs.read().clone();
    // Until it's read: as it was when last shown (the panel opens on it at once).
    let gs = git_state.read().clone().flatten().or_else(|| cwd.as_deref().and_then(|c| crate::keep::recall::<GitState>(&format!("git:{c}"))));

    let Some(cwd) = cwd else {
        if agent_diffs.is_empty() {
            return rsx! {
                div { class: "rp-empty",
                    Icon { i: I::Folder, size: 22 }
                    "This agent has no workspace folder."
                }
            };
        }
        // No folder to compare with git: the edits the agent made.
        return rsx! {
            div { class: "rp-note", Icon { i: I::Folder, size: 13 } "No workspace folder: these are the edits the agent made." }
            div { class: "files-summary",
                Icon { i: I::List, size: 13 }
                "{agent_diffs.len()} Files Edited by Agent"
                span { class: "add", "+{agent_diffs.iter().map(|d| d.added).sum::<u32>()}" }
                span { class: "del", "-{agent_diffs.iter().map(|d| d.removed).sum::<u32>()}" }
            }
            div { class: "diff-list", AgentDiffList { diffs: agent_diffs.clone() } }
        };
    };

    let show_agent = view_agent() || gs.as_ref().map(|g| !g.is_repo).unwrap_or(false);
    let (files, totals, branch, ahead) = match &gs {
        Some(g) if g.is_repo => (g.status.files.clone(), g.status.totals(), g.status.branch.clone().unwrap_or_default(), g.status.ahead),
        _ => (Vec::new(), (0, 0), String::new(), 0),
    };
    let pr = gs.as_ref().and_then(|g| g.pr.clone());
    let base = gs.as_ref().map(|g| g.base.clone()).unwrap_or_else(|| "main".into());
    let reveal = app.ui.read().reveal_file.clone();

    let mut run_git = move |label: &'static str, f: Box<dyn FnOnce() -> anyhow::Result<String> + Send>| {
        busy.set(true);
        spawn(async move {
            let r = tokio::task::spawn_blocking(f).await;
            busy.set(false);
            match r {
                Ok(Ok(out)) => {
                    let line = out.lines().last().unwrap_or("").to_string();
                    app.toast(if line.is_empty() { label.to_string() } else { format!("{label}: {line}") });
                }
                Ok(Err(e)) => app.toast_err(format!("{label} failed: {e}")),
                Err(e) => app.toast_err(e.to_string()),
            }
            nonce += 1;
        });
    };

    let is_repo = gs.as_ref().is_some_and(|g| g.is_repo);
    rsx! {
        div { class: "changes-head",
            div { class: "changes-tabs",
                // What it shows: the folder's changes or the agent's edits.
                div { class: "menu-anchor",
                    button { class: if show_menu() { "changes-pick open" } else { "changes-pick" }, onclick: move |_| show_menu.set(true),
                        span { if show_agent { "Agent Edits" } else { "Local Changes" } }
                        Icon { i: I::ChevronDown, size: 12 }
                    }
                    Dropdown { open: show_menu, up: false,
                        MenuItem { label: "Local Changes".to_string(), sub: is_repo.then(|| format!("{}", files.len())), checked: !show_agent, disabled: !is_repo,
                            onclick: move |_| { show_menu.set(false); view_agent.set(false); } }
                        MenuItem { label: "Agent Edits".to_string(), sub: Some(format!("{}", agent_diffs.len())), checked: show_agent,
                            onclick: move |_| { show_menu.set(false); view_agent.set(true); } }
                    }
                }
                if let Some(p) = &pr {
                    span { class: "on", "PR #{p.number}" }
                }
                div { class: "grow" }
                if pr.is_none() && !branch.is_empty() {
                    span { class: "branch-line", title: if ahead > 0 { format!("{branch} · {ahead} ahead") } else { branch.clone() },
                        Icon { i: I::GitBranch, size: 12 }
                        span { class: "ellipsis", "{branch}" }
                        if let Some((_, Some(b))) = &worktree {
                            Icon { i: I::ArrowRight, size: 12 }
                            span { class: "ellipsis", "{b}" }
                        }
                        if ahead > 0 { span { class: "faint", "↑{ahead}" } }
                    }
                }
            }
            if let Some(p) = pr.clone() {
                div { class: "pr-title",
                    span { class: "ellipsis", "{p.title}" }
                    a { href: "{p.url}", title: "Open on GitHub", Icon { i: I::External, size: 13 } }
                }
                div { class: "row",
                    span { class: if p.state == "MERGED" { "badge-open badge-merged" } else { "badge-open" },
                        Icon { i: I::PullRequest, size: 12 }
                        {if p.is_draft { "Draft".to_string() } else { titlecase(&p.state) }}
                    }
                    span { class: "branch-line", "{p.head}" Icon { i: I::ArrowRight, size: 12 } "{p.base}" }
                }
            }
        }
        if show_agent {
            div { class: "files-summary",
                Icon { i: I::List, size: 13 }
                "{agent_diffs.len()} Files Edited by Agent"
                span { class: "add", "+{agent_diffs.iter().map(|d| d.added).sum::<u32>()}" }
                span { class: "del", "-{agent_diffs.iter().map(|d| d.removed).sum::<u32>()}" }
            }
            div { class: "diff-list",
                if agent_diffs.is_empty() {
                    div { class: "rp-empty", "The agent hasn't edited any files yet." }
                }
                AgentDiffList { diffs: agent_diffs.clone() }
            }
        } else {
            div { class: "files-summary",
                Icon { i: I::List, size: 13 }
                "{files.len()} Files Changed"
                span { class: "add", "+{totals.0}" }
                span { class: "del", "-{totals.1}" }
                div { class: "grow" }
                if let Some(p) = pr.clone().filter(|p| p.state == "OPEN") {
                    button { class: "primary-btn green", disabled: busy(),
                        onclick: {
                            let c = cwd.clone();
                            let _ = p;
                            move |_| { let c = c.clone(); run_git("Merged", Box::new(move || git::merge_pr(Path::new(&c), true))); }
                        },
                        "Squash & Merge"
                    }
                }
            }
            div { class: "diff-list",
                if gs.is_none() {
                    div { class: "rp-empty", super::loaders::Orbit { size: 18 } }
                } else if files.is_empty() {
                    div { class: "rp-empty",
                        Icon { i: I::CircleCheck, size: 22 }
                        "Working tree clean"
                    }
                }
                for f in files.clone() {
                    GitFile {
                        key: "{f.path}",
                        cwd: cwd.clone(),
                        file: f.clone(),
                        // Open by itself only when it's small (a few files,
                        // a few hundred lines), or the one asked for.
                        start_open: (files.len() <= 12 && f.added + f.removed <= 600) || reveal.as_deref().map(|r| r.replace('\\', "/").ends_with(&f.path)).unwrap_or(false),
                        on_change: move |_| nonce += 1,
                    }
                }
            }
            if !files.is_empty() || ahead > 0 {
                div { class: "commit-box",
                    textarea {
                        dir: "auto",
                        placeholder: "{subject_hint}",
                        title: "Leave empty to use the chat title with the agent's summary as the body",
                        value: "{commit_msg}",
                        oninput: move |e| commit_msg.set(e.value()),
                    }
                    div { class: "row", style: "flex-wrap: wrap;",
                        button { class: "primary-btn", disabled: busy() || files.is_empty(),
                            onclick: {
                                let c = cwd.clone();
                                let t = title_default.clone();
                                move |_| {
                                    let msg = if commit_msg().trim().is_empty() { t.clone() } else { commit_msg() };
                                    let c = c.clone();
                                    commit_msg.set(String::new());
                                    run_git("Committed", Box::new(move || git::commit(Path::new(&c), &msg, true)));
                                }
                            },
                            Icon { i: I::CommitV, size: 14 }
                            "Commit"
                        }
                        button { class: "ghost-btn", disabled: busy(),
                            onclick: {
                                let c = cwd.clone();
                                let t = title_default.clone();
                                let has_files = !files.is_empty();
                                move |_| {
                                    let msg = if commit_msg().trim().is_empty() { t.clone() } else { commit_msg() };
                                    let c = c.clone();
                                    commit_msg.set(String::new());
                                    run_git("Pushed", Box::new(move || {
                                        let p = Path::new(&c);
                                        if has_files { git::commit(p, &msg, true)?; }
                                        git::push(p)
                                    }));
                                }
                            },
                            Icon { i: I::CloudUpload, size: 14 }
                            "Commit & Push"
                        }
                        if pr.is_none() {
                            button { class: "ghost-btn", disabled: busy(),
                                onclick: {
                                    let c = cwd.clone();
                                    let t = title.clone();
                                    let msg_default = title_default.clone();
                                    let has_files = !files.is_empty();
                                    let summary = app.peek_session(&id, |s| s.last_assistant_text().unwrap_or_default()).unwrap_or_default();
                                    let branch = branch.clone();
                                    let base = base.clone();
                                    move |_| {
                                        let msg = if commit_msg().trim().is_empty() { msg_default.clone() } else { commit_msg() };
                                        let (c, t, body, branch, base) = (c.clone(), t.clone(), summary.clone(), branch.clone(), base.clone());
                                        run_git("Pull request", Box::new(move || {
                                            let p = Path::new(&c);
                                            if branch == base {
                                                git::checkout_new_branch(p, &format!("lary/{}", git::branch_slug(&t)))?;
                                            }
                                            if has_files { git::commit(p, &msg, true)?; }
                                            git::push(p)?;
                                            git::create_pr(p, &t, &format!("{body}\n\n— Created with Lary"), false)
                                        }));
                                    }
                                },
                                Icon { i: I::PullRequest, size: 13 }
                                "Create PR"
                            }
                        }
                        if let (Some((wt_branch, _)), Some(root)) = (worktree.clone(), repo_root.clone()) {
                            button { class: "ghost-btn", disabled: busy() || !files.is_empty(), title: "Merge this worktree's branch into the main checkout",
                                onclick: move |_| {
                                    let (b, r) = (wt_branch.clone(), root.clone());
                                    run_git("Merged worktree", Box::new(move || git::merge_branch(Path::new(&r), &b)));
                                },
                                Icon { i: I::Layers, size: 13 }
                                "Merge to local"
                            }
                        }
                    }
                }
            }
        }
    }
}

fn titlecase(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut c = lower.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[component]
fn GitFile(cwd: String, file: FileStatus, start_open: bool, on_change: EventHandler<()>) -> Element {
    let app = use_app();
    // Opened or folded as it was left, and its diff as last read (while it's
    // read again), when the panel shows it again.
    let open_key = format!("diff-open:{cwd}\u{0}{}", file.path);
    let diff_key = format!("diff:{cwd}\u{0}{}\u{0}{}\u{0}{}", file.path, file.added, file.removed);
    let mut open = use_signal({
        let k = open_key.clone();
        move || crate::keep::recall::<bool>(&k).unwrap_or(start_open)
    });
    use_effect(move || crate::keep::remember(open_key.clone(), open()));
    let c = cwd.clone();
    let p = file.path.clone();
    let dk = diff_key.clone();
    let diff = use_resource(move || {
        let (c, p, dk) = (c.clone(), p.clone(), dk.clone());
        let o = open();
        async move {
            if !o {
                return None;
            }
            let d = tokio::task::spawn_blocking(move || git::file_diff(Path::new(&c), &p).ok()).await.ok().flatten();
            if let Some(d) = &d {
                crate::keep::remember(dk, d.clone());
            }
            d
        }
    });
    let code = if file.code == '?' { 'Q' } else { file.code };
    let code_label = if file.code == '?' { 'U' } else { file.code };
    let f2 = file.clone();
    let cwd2 = cwd.clone();
    rsx! {
        div { class: "diff-file",
            div { class: "diff-file-head", onclick: move |_| open.toggle(),
                span { class: "faint", if open() { Icon { i: I::ChevronDown, size: 12 } } else { Icon { i: I::ChevronRight, size: 12 } } }
                span { class: "code-status {code}", "{code_label}" }
                span { class: "path", title: "{file.path}",
                    {
                        let (dir, name) = split_path(&file.path);
                        rsx! { if !dir.is_empty() { span { class: "dir", "{dir}/" } } "{name}" }
                    }
                }
                div { class: "actions",
                    span { class: "add", style: "font-size: var(--ui-xs);", "+{file.added}" }
                    span { class: "del", style: "font-size: var(--ui-xs);", "-{file.removed}" }
                    button { class: "icon-btn sm", title: "Discard changes",
                        onclick: move |e| {
                            e.stop_propagation();
                            match git::discard(Path::new(&cwd2), &f2) {
                                Ok(()) => { app.toast(format!("Discarded {}", short_path(&f2.path))); on_change.call(()); }
                                Err(e) => app.toast_err(e.to_string()),
                            }
                        },
                        Icon { i: I::Undo, size: 12 }
                    }
                }
            }
            if open() {
                match diff.read().clone().flatten().or_else(|| crate::keep::recall::<String>(&diff_key)) {
                    Some(d) => rsx! { DiffView { unified: d } },
                    None => rsx! { div { style: "padding: 8px 16px", class: "faint", "Loading…" } },
                }
            }
        }
    }
}

#[component]
fn AgentDiffList(diffs: Vec<FileDiff>) -> Element {
    // Open by themselves only when they're few and small.
    let few = diffs.len() <= 12;
    rsx! {
        for d in diffs {
            AgentDiff { key: "{d.path}", start_open: few && d.added + d.removed <= 600, d: d.clone() }
        }
    }
}

#[component]
fn AgentDiff(d: FileDiff, start_open: bool) -> Element {
    let mut open = use_signal(|| start_open);
    // Worked out once it's open, once for each version of the edit.
    let unified = use_memo(use_reactive!(|d| {
        if !open() {
            return None;
        }
        Some(d.unified.clone().unwrap_or_else(|| synth_unified(d.old_text.as_deref().unwrap_or(""), d.new_text.as_deref().unwrap_or(""))))
    }));
    rsx! {
        div { class: "diff-file",
            div { class: "diff-file-head", onclick: move |_| open.toggle(),
                span { class: "faint", if open() { Icon { i: I::ChevronDown, size: 12 } } else { Icon { i: I::ChevronRight, size: 12 } } }
                span { class: "path", title: "{d.path}",
                    {
                        let (dir, name) = split_path(&d.path);
                        rsx! { if !dir.is_empty() { span { class: "dir", "{dir}/" } } "{name}" }
                    }
                }
                div { class: "actions",
                    span { class: "add", style: "font-size: var(--ui-xs);", "+{d.added}" }
                    span { class: "del", style: "font-size: var(--ui-xs);", "-{d.removed}" }
                }
            }
            if let Some(unified) = unified() {
                DiffView { unified }
            }
        }
    }
}

fn synth_unified(old: &str, new: &str) -> String {
    // Real unified diff (with line numbers) so the review pane matches git.
    similar::TextDiff::from_lines(old, new).unified_diff().context_radius(3).to_string()
}

#[component]
pub fn DiffView(unified: String) -> Element {
    // Parse into rows with new-file line numbers.
    let mut rows: Vec<(&'static str, Option<u32>, String)> = Vec::new();
    let mut new_ln: u32 = 0;
    for l in unified.lines() {
        if l.starts_with("diff --git") || l.starts_with("index ") || l.starts_with("--- ") || l.starts_with("+++ ") || l.starts_with("new file") || l.starts_with("deleted file") {
            continue;
        }
        if let Some(rest) = l.strip_prefix("@@") {
            if let Some(plus) = rest.split('+').nth(1) {
                new_ln = plus.split([',', ' ']).next().and_then(|n| n.parse().ok()).unwrap_or(1);
            }
            rows.push(("hunk", None, l.to_string()));
            continue;
        }
        if let Some(t) = l.strip_prefix('+') {
            rows.push(("add", Some(new_ln), t.to_string()));
            new_ln += 1;
        } else if let Some(t) = l.strip_prefix('-') {
            rows.push(("del", None, t.to_string()));
        } else {
            let t = l.strip_prefix(' ').unwrap_or(l);
            rows.push(("ctx", Some(new_ln), t.to_string()));
            new_ln += 1;
        }
    }
    // A long diff draws its first lines; the rest on asking (thousands of
    // lines drawn at once slow the whole window).
    let mut all = use_signal(|| false);
    let total = rows.len();
    let truncated = total > 3000;
    let limit = if all() { 3000 } else { 300 };
    let more = total.min(3000).saturating_sub(limit);
    rows.truncate(limit);
    rsx! {
        div { class: "diff-body",
            // As wide as the longest line: every line's color reaches the end
            // when the diff is scrolled sideways.
            div { class: "diff-lines",
                for (i, (kind, ln, text)) in rows.into_iter().enumerate() {
                    div { key: "{i}", class: "diff-line {kind}",
                        span { class: "ln", {ln.map(|n| n.to_string()).unwrap_or_default()} }
                        span { class: "tx", "{text}" }
                    }
                }
            }
            if more > 0 {
                button { class: "load-earlier diff-more", onclick: move |e| { e.stop_propagation(); all.set(true); },
                    "Show {more} more lines"
                }
            } else if truncated && all() {
                div { class: "faint", style: "padding: 6px 16px;", "Diff truncated" }
            }
        }
    }
}

// ----------------------------------------------------------------- browser

/// The agents' browser, live: what an agent does there shows here, and the
/// user can click, scroll and type in it too.
/// The cursor in the Browser tab's address bar (after a new tab opens).
fn focus_address() {
    document::eval("setTimeout(() => { const i = document.querySelector('.browser-bar .url-input'); if (i) { i.focus(); i.select(); } }, 30)");
}

/// Right-click menu of a browser tab.
#[component]
fn BrowserTabMenu(id: u64, x: f64, y: f64, onclose: EventHandler<()>) -> Element {
    use crate::browser_host as host;
    let app = use_app();
    use_effect(use_reactive!(|x, y| {
        document::eval(&super::place_at_js("browser-tab-menu", x, y, true));
    }));
    let st = host::STATE();
    let Some(tab) = st.tabs.iter().find(|t| t.id == id).cloned() else { return rsx! {} };
    let mine = st.mine();
    let at = mine.iter().position(|t| t.id == id).unwrap_or(0);
    let page = !host::is_blank(&tab.url);
    let web = tab.url.starts_with("http://") || tab.url.starts_with("https://");
    let item = move |label: &'static str, icon: I, kb: &'static str, enabled: bool, f: Box<dyn Fn()>| {
        rsx! {
            button { class: if enabled { "menu-item" } else { "menu-item disabled" },
                onclick: move |_| {
                    if enabled {
                        onclose.call(());
                        f();
                    }
                },
                span { class: "muted", Icon { i: icon, size: 14 } }
                span { "{label}" }
                if !kb.is_empty() { span { class: "kb", "{kb}" } }
            }
        }
    };
    let (u1, u2) = (tab.url.clone(), tab.url.clone());
    let owner = tab.owner.clone();
    rsx! {
        div { class: "menu-backdrop ctx-block", style: "z-index: 1499;",
            onclick: move |_| onclose.call(()),
            oncontextmenu: move |e| { e.prevent_default(); onclose.call(()); },
        }
        div { id: "browser-tab-menu", class: "menu ctx-menu", style: "left: {x}px; top: {y}px; visibility: hidden;",
            {item("New Tab to the Right", I::Plus, "", true, Box::new(move || { host::new_tab_after(id, ""); focus_address(); }))}
            div { class: "menu-sep" }
            {item("Reload", I::Refresh, "", page, Box::new(move || host::reload_tab(id)))}
            {item("Duplicate", I::CopyPlus, "", page, Box::new(move || host::duplicate_tab(id)))}
            {item("Copy Address", I::Link, "", page, Box::new(move || app.copy_text(&u1)))}
            {item("Open in Your Browser", I::External, "", web, Box::new(move || { let _ = open::that(u2.clone()); }))}
            {item("Add to Chat", I::MessagePlus, "", page, Box::new(move || host::to_chat(&id.to_string(), Some(owner.clone()))))}
            {item(if tab.devtools { "Close Developer Tools" } else { "Developer Tools" }, I::Code, "F12", page, Box::new(move || { host::activate(id); host::devtools(); }))}
            div { class: "menu-sep" }
            {item("Close", I::X, "Middle-click", true, Box::new(move || host::close_tab(id)))}
            {item("Close Other Tabs", I::X, "", mine.len() > 1, Box::new(move || host::close_others(id, false)))}
            {item("Close Tabs to the Right", I::X, "", at + 1 < mine.len(), Box::new(move || host::close_others(id, true)))}
        }
    }
}

#[component]
fn BrowserTab() -> Element {
    use crate::browser_host as host;
    let st = host::STATE();
    let active = st.active.and_then(|id| st.tabs.iter().find(|t| t.id == id).cloned());
    // The chat's tabs from when Lary last closed come back the first
    // time its browser is shown.
    let owner = use_memo(|| host::STATE.read().owner.clone());
    use_hook(host::prepare_engine);
    use_effect(move || host::restore(&owner()));
    let mut input = use_signal(String::new);
    let mut editing = use_signal(|| false);
    // A tab's right-click menu: (tab, x, y).
    let mut tab_menu = use_signal(|| None::<(u64, f64, f64)>);
    // What the engine draws itself follows the theme.
    let app = use_app();
    use_effect(move || host::set_dark(app.ui.read().dark));
    // The address follows the page unless the user is typing one.
    let shown_url = active.as_ref().map(|t| t.url.clone()).unwrap_or_default();
    use_effect(use_reactive!(|shown_url| {
        if !*editing.peek() {
            input.set(if host::is_blank(&shown_url) { String::new() } else { shown_url });
        }
    }));
    // The tab shown is in view in its row, however many there are.
    let (active_id, n_tabs) = (st.active, st.mine().len());
    use_effect(use_reactive!(|active_id, n_tabs| {
        let _ = (active_id, n_tabs);
        document::eval("requestAnimationFrame(() => document.querySelector('.browser-tabs .browser-tab.on')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }))");
    }));
    let loading = active.as_ref().is_some_and(|t| t.loading);
    let has_page = active.is_some();
    let url_now = active.as_ref().map(|t| t.url.clone()).unwrap_or_default();
    let external = has_page && (url_now.starts_with("http://") || url_now.starts_with("https://"));
    let url_open = url_now.clone();
    let tools_on = active.as_ref().is_some_and(|t| t.devtools);
    // This chat's tabs (each chat has a browser of its own).
    let mine = st.mine();
    // A tab its agent locked takes no input from the user while the chat
    // runs (they watch); pointing at the page offers to unlock it.
    let running = app.is_running(&st.owner);
    for t in &mine {
        host::set_locked(t.id, t.locked && running);
    }
    let unlock = active.as_ref().filter(|t| t.locked && running && host::LOCK_HOVER() == Some(t.id)).map(|t| t.id);
    rsx! {
        if mine.len() > 1 {
            div { class: "browser-tabs", "data-sort": "browser-tabs", "data-sort-axis": "x",
                for t in mine {
                    {
                        let on = Some(t.id) == st.active;
                        let label = tab_label(&t);
                        let class = if on { "browser-tab on" } else if t.asleep { "browser-tab asleep" } else { "browser-tab" };
                        // (Asleep: its page was closed to free its memory.)
                        let tip = if t.asleep { format!("{}\nAsleep to save memory: it loads again when you open it", t.url) } else { t.url.clone() };
                        rsx! {
                            div { key: "{t.id}", class: "{class}", title: "{tip}", "data-sort-key": "{t.id}",
                                "data-drag-session": if host::is_blank(&t.url) { String::new() } else { format!("page:{}", t.id) },
                                "data-drag-title": "{label}",
                                "data-ctx": "tab",
                                onclick: move |_| host::activate(t.id),
                                // The middle button closes it, as in browsers.
                                onmousedown: move |e| {
                                    if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Auxiliary) {
                                        e.prevent_default();
                                        host::close_tab(t.id);
                                    }
                                },
                                oncontextmenu: move |e| {
                                    e.prevent_default();
                                    let c = e.client_coordinates();
                                    tab_menu.set(Some((t.id, c.x, c.y)));
                                },
                                if t.loading { super::loaders::Orbit { size: 12 } } else if t.asleep { Icon { i: I::Moon, size: 12 } } else { Icon { i: I::Globe, size: 12 } }
                                span { class: "t", "{label}" }
                                button { class: "x", title: "Close tab",
                                    onclick: move |e| { e.stop_propagation(); host::close_tab(t.id); },
                                    Icon { i: I::X, size: 10 }
                                }
                            }
                        }
                    }
                }
            }
        }
        div { class: "browser-bar",
            button { class: "icon-btn sm", title: "Back", disabled: !active.as_ref().is_some_and(|t| t.can_back), onclick: move |_| host::back(), Icon { i: I::ArrowLeft, size: 14 } }
            button { class: "icon-btn sm", title: "Forward", disabled: !active.as_ref().is_some_and(|t| t.can_forward), onclick: move |_| host::forward(), Icon { i: I::ArrowRight, size: 14 } }
            if loading {
                button { class: "icon-btn sm", title: "Stop", onclick: move |_| host::stop(), Icon { i: I::X, size: 14 } }
            } else {
                button { class: "icon-btn sm", title: "Reload", disabled: !has_page, onclick: move |_| host::reload(), Icon { i: I::Refresh, size: 13 } }
            }
            input { class: "url-input",
                placeholder: "Search or enter an address",
                value: "{input}",
                spellcheck: "false",
                onfocus: move |_| {
                    editing.set(true);
                    // The whole address, ready to be replaced (as browsers do).
                    document::eval("setTimeout(() => document.querySelector('.browser-bar .url-input')?.select(), 0)");
                },
                onblur: move |_| editing.set(false),
                oninput: move |e| input.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter && !input().trim().is_empty() {
                        host::navigate(input().trim());
                        editing.set(false);
                        document::eval("document.querySelector('.browser-bar .url-input')?.blur()");
                    }
                    if e.key() == Key::Escape {
                        input.set(if host::is_blank(&url_now) { String::new() } else { url_now.clone() });
                        document::eval("document.querySelector('.browser-bar .url-input')?.blur()");
                    }
                },
            }
            button { class: "icon-btn sm", title: "New tab",
                onclick: move |_| {
                    host::new_tab("");
                    focus_address();
                },
                Icon { i: I::Plus, size: 14 }
            }
            button { class: if host::ANNOTATING() { "icon-btn sm annotate on" } else { "icon-btn sm annotate" },
                title: if host::ANNOTATING() { "Stop annotating (Esc)" } else { "Annotate: point at elements, click one (Shift+click for more), write what to do, Enter attaches it to the chat" },
                disabled: !has_page,
                onclick: move |_| host::annotate(!host::ANNOTATING()),
                Icon { i: I::Annotate, size: 14 }
            }
            // Where they dock is DevTools' own choice (⋮ → Dock side), as in Chrome.
            button { class: if tools_on { "icon-btn sm tools on" } else { "icon-btn sm tools" },
                title: if tools_on { "Developer tools: close (F12)" } else { "Developer tools (F12)" },
                disabled: !has_page,
                onclick: move |_| host::devtools(),
                Icon { i: I::Code, size: 13 }
            }
            button { class: "icon-btn sm", title: "Open in your browser", disabled: !external,
                onclick: move |_| { let _ = open::that(url_open.clone()); },
                Icon { i: I::External, size: 13 }
            }
            if loading { div { class: "browser-progress" } }
        }
        if let Some((id, x, y)) = tab_menu() {
            BrowserTabMenu { id, x, y, onclose: move |_| tab_menu.set(None) }
        }
        // The page itself is a native view laid over this area.
        div { id: "lb-area", class: "browser-area",
            // The page's picture while a dialog is over it.
            if let Some(shot) = host::SNAPSHOT() {
                img { class: "browser-snap", src: "data:image/jpeg;base64,{shot}", draggable: "false" }
            }
            // The pointer is on a page its agent locked: this unlocks it, for
            // the user to use it too (the agent is told). The page shows it
            // through a cut of its own.
            if let Some(id) = unlock {
                button { class: "lb-unlock", title: "Unlock to use the page too",
                    onclick: move |_| host::unlock(id, true),
                    onmouseleave: move |_| host::left_unlock(),
                    Icon { i: I::Pointer, size: 18 }
                }
            }
            if let Some((code, url)) = active.as_ref().and_then(|t| Some((t.error.clone()?, t.url.clone()))) {
                {
                    let (title, detail) = page_error(&code, &page_host(&url));
                    let host = page_host(&url);
                    let search = matches!(code.as_str(), "ERR_NAME_NOT_RESOLVED" | "ERR_NAME_RESOLUTION_FAILED") || code.starts_with("DNS_PROBE");
                    rsx! {
                        div { class: "browser-empty browser-error",
                            Icon { i: I::Globe, size: 22 }
                            div { class: "t", "{title}" }
                            div { class: "d", "{detail}" }
                            div { class: "code", "{code}" }
                            div { class: "row", style: "gap: 8px; margin-top: 6px;",
                                button { class: "primary-btn", onclick: move |_| host::reload(), "Try again" }
                                if search {
                                    button { class: "ghost-btn", onclick: move |_| host::navigate(&host), "Search for it" }
                                }
                            }
                        }
                    }
                }
            }
            // The engine's runtime on its way (it comes once), or not.
            if let host::Engine::Fetching { done, total } = host::ENGINE() {
                {
                    let pct = if total > 0 { done as f64 / total as f64 * 100.0 } else { 0.0 };
                    let mb = |b: u64| (b as f64 / 1e6).round() as u64;
                    rsx! {
                        div { class: "browser-empty browser-error",
                            Icon { i: I::Globe, size: 22 }
                            div { class: "t", "Getting Lary's browser ready" }
                            if total > 0 {
                                div { class: "d", "Its Chromium engine comes once: {mb(done)} of {mb(total)} MB." }
                            } else {
                                div { class: "d", "Its Chromium engine comes once." }
                            }
                            div { class: "engine-bar", div { class: "fill", style: "width: {pct:.1}%;" } }
                        }
                    }
                }
            } else if let host::Engine::Failed(e) = host::ENGINE() {
                div { class: "browser-empty browser-error",
                    Icon { i: I::Globe, size: 22 }
                    div { class: "t", "The browser engine isn't here" }
                    div { class: "d", "{e}" }
                    button { class: "primary-btn", onclick: move |_| host::retry_engine(), "Try again" }
                }
            } else if !has_page || active.as_ref().is_some_and(|t| host::is_blank(&t.url) && t.error.is_none()) {
                div { class: "browser-empty",
                    Icon { i: I::Globe, size: 22 }
                    if let Some(e) = st.error.clone() {
                        div { class: "t", "The browser couldn't start" }
                        div { class: "d", "{e}" }
                    } else if has_page {
                        div { class: "t", "New Tab" }
                        div { class: "d", "Type an address or search above." }
                    } else {
                        div { class: "t", "Lary's browser" }
                        div { class: "d", if lary_agents::browser::SUPPORTED { "Type an address above. Agents browse here with their browser tools, in the same pages you see." } else { "Type an address above to browse here." } }
                    }
                }
            }
        }
    }
}

/// What to say for a page Chrome couldn't load (its error code): a title and
/// a line on what to do.
fn page_error(code: &str, host: &str) -> (String, String) {
    let host = if host.is_empty() { "The site" } else { host };
    match code {
        "ERR_NAME_NOT_RESOLVED" | "ERR_NAME_RESOLUTION_FAILED" => ("This site can't be found".into(), format!("{host}'s address couldn't be found. Check the spelling, or search for it.")),
        c if c.starts_with("DNS_PROBE") => ("This site can't be found".into(), format!("{host}'s address couldn't be found. Check the spelling, or search for it.")),
        "ERR_CONNECTION_REFUSED" => (format!("{host} refused to connect"), "Nothing is answering at this address. If it's a local server, check that it's running.".into()),
        "ERR_INTERNET_DISCONNECTED" => ("You're offline".into(), "Check your internet connection, then try again.".into()),
        "ERR_CONNECTION_TIMED_OUT" | "ERR_TIMED_OUT" => (format!("{host} took too long to respond"), "The site may be busy or down. Try again in a moment.".into()),
        "ERR_CONNECTION_RESET" | "ERR_CONNECTION_CLOSED" | "ERR_EMPTY_RESPONSE" => ("The connection was interrupted".into(), format!("{host} closed the connection before the page loaded.")),
        "ERR_TOO_MANY_REDIRECTS" => ("This page keeps redirecting".into(), format!("{host} sent the browser around in a loop. Clearing its cookies may help.")),
        "ERR_FILE_NOT_FOUND" => ("File not found".into(), "It may have been moved, renamed or deleted.".into()),
        c if c.starts_with("HTTP ERROR") => ("This page isn't working".into(), format!("{host} couldn't handle the request.")),
        _ => ("This page couldn't load".into(), format!("{host} can't be reached right now.")),
    }
}

/// A page's host name, for a tab without a title yet.
fn page_host(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url).to_string()
}

/// A page tab's name: its page's title, "New Tab" for a new one.
fn tab_label(t: &crate::browser_host::Tab) -> String {
    if crate::browser_host::is_blank(&t.url) {
        "New Tab".into()
    } else if !t.title.is_empty() {
        t.title.clone()
    } else {
        page_host(&t.url)
    }
}

/// Latest diff per file from the agent's own tool calls.
fn agent_diffs_of(session: &lary_core::Session, cwd: Option<&str>) -> Vec<FileDiff> {
    let mut out: Vec<FileDiff> = Vec::new();
    for m in &session.messages {
        for t in m.tool_calls() {
            if t.is_error {
                continue;
            }
            for d in &t.diffs {
                let mut d = d.clone();
                d.path = relative_to(&d.path, cwd);
                if let Some(e) = out.iter_mut().find(|x| x.path == d.path) {
                    e.added += d.added;
                    e.removed += d.removed;
                    if d.unified.is_some() || d.new_text.is_some() {
                        e.unified = match (&e.unified, &d.unified) {
                            (Some(a), Some(b)) => Some(format!("{a}{b}")),
                            (_, b) => b.clone().or(e.unified.clone()),
                        };
                        if d.new_text.is_some() {
                            e.old_text = d.old_text.clone();
                            e.new_text = d.new_text.clone();
                        }
                    }
                } else {
                    out.push(d);
                }
            }
        }
    }
    out
}

/// Show agent edit paths relative to the workspace when they're inside it.
fn relative_to(path: &str, root: Option<&str>) -> String {
    let norm = |s: &str| s.replace('\\', "/");
    let p = norm(path);
    if let Some(r) = root {
        let r = norm(r);
        let r = r.trim_end_matches('/');
        if p.len() > r.len() + 1 && p[..r.len()].eq_ignore_ascii_case(r) && p.as_bytes()[r.len()] == b'/' {
            return p[r.len() + 1..].to_string();
        }
    }
    p
}

fn split_path(p: &str) -> (String, String) {
    let norm = p.replace('\\', "/");
    match norm.rsplit_once('/') {
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => (String::new(), norm),
    }
}
