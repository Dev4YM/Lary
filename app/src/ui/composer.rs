//! The prompt composer: a pill with a "+" menu, the input, one agent +
//! model picker (brand logos) and send / stop, with the branch and
//! environment pickers underneath.

use std::sync::{Mutex, OnceLock};

use dioxus::html::HasFileData;
use dioxus::prelude::*;
use lary_agents::harness::HarnessItem;
use lary_core::{lsf::short_path, AgentKind, BusySend, Part, Protocol};

use super::mentions::MentionChip;
use super::{Dropdown, MenuItem};
use crate::icons::{Icon, I};
use crate::logos::{agent_logo, model_logo, Logo};
use crate::state::{use_app, App, SettingsTab};

mod insert_menu;
use insert_menu::{Level, Sugg, SuggAct};

/// Model choices of Lary Chat (each API account's models, as
/// `account/model`) and custom agents.
fn listed_models(app: &App, agent: &AgentKind) -> Option<Vec<String>> {
    let cfg = app.config.read();
    if agent.spec().protocol == Protocol::HttpChat {
        return Some(
            cfg.accounts_for(agent)
                .into_iter()
                .filter_map(|a| match &a.auth {
                    lary_core::AccountAuth::Api(api) => Some(api.models.iter().map(move |m| format!("{}/{}", a.id, m))),
                    _ => None,
                })
                .flatten()
                .collect(),
        );
    }
    match agent {
        AgentKind::Custom(id) => Some(cfg.custom_agent(id).map(|c| c.models.clone()).unwrap_or_default()),
        _ => None,
    }
}

/// One option of an agent mode group, as the composer shows it.
#[derive(Clone, PartialEq)]
pub struct ModeOptView {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// An agent mode group ("Mode", "Permissions", …) with the chosen option and
/// the one used when nothing is picked.
#[derive(Clone, PartialEq)]
pub struct ModeGroupView {
    pub label: &'static str,
    pub options: Vec<ModeOptView>,
    pub chosen: usize,
    pub default: usize,
}

/// The agent's own mode groups (Claude Code permission modes, Codex plan +
/// permissions, …) with the current picks resolved against the agent's
/// default and the global autonomy level.
pub fn mode_view(app: &App, agent: &AgentKind, picks: [Option<String>; 2]) -> Vec<ModeGroupView> {
    let spec = agent.spec();
    let cfg = app.config.read();
    let ac = cfg.agent(agent);
    let defaults = [ac.default_mode.clone(), ac.default_permission.clone()];
    let run_mode = cfg.settings.run_mode;
    spec.mode_groups
        .iter()
        .enumerate()
        .map(|(gi, g)| {
            let pos = |id: Option<&str>| id.and_then(|id| g.options.iter().position(|o| o.id == id)).unwrap_or(0);
            let default = pos(spec.mode_option(gi, None, defaults.get(gi).and_then(|d| d.as_deref()), run_mode).map(|o| o.id));
            let chosen = pos(spec.mode_option(gi, picks.get(gi).and_then(|p| p.as_deref()), defaults.get(gi).and_then(|d| d.as_deref()), run_mode).map(|o| o.id));
            ModeGroupView {
                label: g.label,
                options: g.options.iter().map(|o| ModeOptView { id: o.id, label: o.label, description: o.description }).collect(),
                chosen,
                default,
            }
        })
        .collect()
}

/// The value stored for picking option `oi` of a group: `None` for the
/// group's default, so the session keeps following the agent's settings.
fn pick_value(g: &ModeGroupView, oi: usize) -> Option<String> {
    if oi == g.default {
        None
    } else {
        g.options.get(oi).map(|o| o.id.to_string())
    }
}

/// The plan-like option of the first group (Plan, or Droid's Spec).
fn plan_option(agent: &AgentKind) -> Option<&'static str> {
    agent.spec().mode_groups.first().and_then(|g| g.find("plan")).map(|o| o.id)
}

/// Model and effort for the composer button ("Opus 5.5", "Extra high"):
/// the session's picks, else the defaults — the agent's own for the
/// chat's account when Lary has none, so it reads what will really run.
fn model_display(app: &App, agent: &AgentKind, account: Option<&str>, model: &Option<String>, effort: &Option<String>, fast: bool, ultracode: bool) -> (String, String) {
    use crate::agent_models as am;
    if agent.spec().protocol == Protocol::HttpChat {
        let name = match model {
            Some(m) => lary_core::models::lookup(m.split_once('/').map(|(_, b)| b).unwrap_or(m)).map(|i| i.short_name()).unwrap_or_else(|| lary_core::models::pretty_name(m)),
            None => "Auto".into(),
        };
        return (name, String::new());
    }
    let r = am::resolve_for(app, agent, account, model.as_deref(), effort.as_deref());
    let name = match (&r.family, &r.model) {
        (Some(f), Some(m)) if f != m => am::short_name(app, agent, f),
        (_, Some(m)) => am::short_name(app, agent, m),
        _ => "Auto".into(),
    };
    let mut extra: Vec<String> = Vec::new();
    if let (Some(ctx), Some(fam)) = (&r.context, r.family.as_deref()) {
        let params = am::choices(app, agent).into_iter().find(|c| c.id == fam).and_then(|c| c.params);
        if let Some(p) = params.filter(|p| p.default_context.as_deref() != Some(ctx.as_str())) {
            extra.push(p.contexts.iter().find(|(v, _)| v == ctx).map(|(_, l)| l.clone()).unwrap_or_else(|| ctx.to_uppercase()));
        }
    }
    extra.extend(r.effort.as_deref().filter(|e| *e != "ultracode").map(lary_agents::models::effort_label));
    if r.fast || (fast && offers_fast(app, agent, model.as_deref())) {
        extra.push("Fast".into());
    }
    if ultracode && *agent == AgentKind::ClaudeCode {
        extra.push("Ultracode".into());
    }
    (name, extra.join(" · "))
}

/// Whether the model a chat runs offers a Fast switch of the chat's own
/// (Claude Code's fast mode, Codex's priority tier).
fn offers_fast(app: &App, agent: &AgentKind, model: Option<&str>) -> bool {
    if !lary_agents::request::takes_fast(agent) {
        return false;
    }
    let r = crate::agent_models::resolve(app, agent, model, None);
    let Some(id) = r.family.or(r.model) else { return false };
    crate::agent_models::choices(app, agent).into_iter().find(|c| c.id == id).is_some_and(|c| c.fast)
}

/// How a model choice reads in the picker: (label, note, "1M · $4 / $20",
/// tooltip).
fn model_row_text(m: &Option<String>) -> (String, String, String, String) {
    use lary_core::models::{self, money, tokens_short};
    let Some(id) = m.as_deref() else {
        return ("Auto".into(), "Agent's default".into(), String::new(), "Let the agent use its default model".into());
    };
    let info = models::lookup(id);
    let meta = info
        .as_ref()
        .map(|i| {
            let mut b = Vec::new();
            if let Some(c) = i.context {
                b.push(tokens_short(c));
            }
            if let Some(p) = &i.price {
                b.push(p.short());
            }
            b.join(" · ")
        })
        .unwrap_or_default();
    let (label, note) = match models::alias(id) {
        Some((_, l)) => (l.to_string(), info.as_ref().map(|i| format!("latest · {}", i.short_name())).unwrap_or_else(|| "latest".into())),
        None => (models::display_name(id), info.as_ref().and_then(|i| i.tag.clone()).unwrap_or_default()),
    };
    let tip = match &info {
        Some(i) => {
            let mut t = format!("{id}\n{}", i.vendor.name());
            if let Some(c) = i.context {
                t.push_str(&format!(" · {} context", tokens_short(c)));
            }
            if let Some(o) = i.max_output {
                t.push_str(&format!(" · {} output", tokens_short(o)));
            }
            if let Some(p) = &i.price {
                t.push_str(&format!("\nInput {} · Output {} per 1M tokens", money(p.input), money(p.output)));
                if let Some(c) = p.cache_read {
                    t.push_str(&format!(" · Cache read {}", money(c)));
                }
            }
            t
        }
        None => id.to_string(),
    };
    (label, note, meta, tip)
}

const TIPS: &[&str] = &[
    "Type @ to mention a file, / for commands",
    "Continue any session with another agent from the model picker",
    "Ctrl+K searches every agent and chat you have",
    "Import ChatGPT and Claude.ai exports from File → Import Session",
    "Multitask runs one prompt on several agents in parallel",
    "Right-click anything for Lary's menu",
    "Every session is a portable .lsf file — export it from the … menu",
];

/// What the composer needs from its session (memoized so a streaming
/// reply doesn't re-render the composer).
#[derive(Clone, PartialEq)]
struct SessInfo {
    agent: AgentKind,
    model: Option<String>,
    mode: Option<String>,
    permission: Option<String>,
    effort: Option<String>,
    fast: bool,
    ultracode: bool,
    worktree: bool,
    /// The worktree it runs in, when that was there before the chat.
    existing: Option<String>,
    usage: lary_core::Usage,
    /// Context in use and the window, as last reported.
    context: Option<(u64, Option<u64>)>,
    cost: Option<f64>,
    messages: usize,
    cwd: Option<String>,
    account: Option<String>,
    run_as: Option<String>,
    /// Nothing sent yet: who the chat runs as can still change.
    fresh: bool,
}

#[component]
pub fn Composer(
    session_id: Option<String>,
    #[props(default = false)] home: bool,
    /// DOM id of the text box (a split view has two composers).
    #[props(default = "composer-input")] input_id: &'static str,
) -> Element {
    let mut app = use_app();
    // What was typed here last time (this chat's, or the new agent
    // screen's), saved as it changes; the box is keyed by its chat.
    let keep_key = crate::keep::key(session_id.as_deref());
    let kept = use_hook({
        let k = keep_key.clone();
        move || crate::keep::input(&k)
    });
    let mut text = use_signal(|| kept.text.clone());
    // Bumped whenever Lary itself changes the text (not the user typing):
    // the box takes those writes, and drops older copies of what was typed
    // that reach it after the user moved on (they'd throw the caret to the end).
    let put_gen = use_signal(|| 0u64);
    let attachments: Signal<Vec<Part>> = use_signal(|| kept.attachments.clone());
    // The card open above the box (the queue, running agents or terminals),
    // kept with the chat; the queued row being dragged and where it would
    // land, and the queued message being edited with the draft it set aside.
    let mut dock = super::use_kept(session_id.as_deref().unwrap_or_default(), "dock", || None::<super::tasks::DockCard>);
    let mut q_drag = use_signal(|| None::<usize>);
    let mut q_over = use_signal(|| None::<usize>);
    let q_edit = use_signal(|| None::<(u64, String, Vec<Part>, Vec<MentionChip>)>);
    let mut send_menu = use_signal(|| false);
    // Files, folders, chats, the diff, skills and subagents the text refers
    // to: each sits in the text as a marked token (see `mentions`).
    let mut mentions: Signal<Vec<MentionChip>> = use_signal(|| kept.mentions.clone());
    // While a queued message is being edited, the message set aside is
    // what's kept.
    use_effect(move || {
        let input = match &*q_edit.read() {
            Some((_, t, a, m)) => crate::keep::Input::new(t.clone(), a.clone(), m.clone()),
            None => crate::keep::Input::new(text.read().clone(), attachments.read().clone(), mentions.read().clone()),
        };
        crate::keep::set_input(&keep_key, input);
    });
    let plus_menu = use_signal(|| false);
    let mut model_menu = use_signal(|| false);
    let env_menu = use_signal(|| false);
    let mut ws_menu = use_signal(|| false);
    let mut pj_query = use_signal(String::new);
    let mut multi_menu = use_signal(|| false);
    let mut model_query = use_signal(String::new);
    let mut multi: Signal<Vec<AgentKind>> = use_signal(Vec::new);
    let tip_idx = use_hook(|| (chrono::Utc::now().timestamp() as usize) % TIPS.len());
    let mut hl = use_signal(|| 0usize);
    let mut dismissed = use_signal(|| None::<String>);
    // Where the caret is, as how many characters follow it: typing and
    // deleting before it don't change that, so the @ and / menu follows the
    // text before the caret without waiting for the box to report it.
    let mut after = use_signal(|| 0usize);
    // The pages opened in the @ / / menu, for the token they were opened from.
    let mut dragging = use_signal(|| false);
    let mut overflow = use_signal(|| false);
    // Only the newest width measurement counts (older ones can land late).
    let mut measure_seq = use_signal(|| 0u64);

    // The box of the chat on screen (in focus, when split into widgets):
    // focus and pasted files go to it.
    let primary = match &session_id {
        Some(sid) => app.view.read().session_id() == Some(sid.as_str()),
        None => input_id == "composer-input",
    };
    // Pick up attachments produced elsewhere (paste, drop, menus).
    let inbox_len = crate::state::use_ui(|u| u.attach_inbox.len())();
    use_effect(use_reactive!(|inbox_len| {
        if inbox_len > 0 && primary {
            let mut app = app;
            let items = std::mem::take(&mut app.ui.write().attach_inbox);
            let mut at = attachments;
            at.write().extend(items);
        }
    }));
    // Objects dropped in for this composer (a dragged browser page), and
    // their pictures.
    let chip_len = crate::state::use_ui(|u| u.chip_inbox.len())();
    let sid_chip = session_id.clone();
    use_effect(use_reactive!(|chip_len| {
        if chip_len == 0 {
            return;
        }
        let mut app = app;
        let mut text = text;
        let mine: Vec<(MentionChip, Option<lary_core::Part>)> = {
            let mut ui = app.ui.write();
            let (m, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut ui.chip_inbox).into_iter().partition(|(sid, _, _)| *sid == sid_chip);
            ui.chip_inbox = rest;
            m.into_iter().map(|(_, c, p)| (c, p)).collect()
        };
        let mut add: Vec<String> = Vec::new();
        for (chip, picture) in mine {
            let chip = super::mentions::unique(&mentions.read(), chip);
            add.push(chip.marked());
            mentions.write().push(chip);
            if let Some(p) = picture {
                let mut at = attachments;
                at.write().push(p);
            }
        }
        if !add.is_empty() {
            let cur = text.read().clone();
            let sep = if cur.is_empty() || cur.ends_with(' ') || cur.ends_with('\n') { "" } else { " " };
            text.set(format!("{cur}{sep}{} ", add.join(" "))); bump(put_gen);
            app.ui.write().focus_composer += 1;
        }
    }));
    // Text dropped in for this composer (a dragged chat added as context).
    let compose_len = crate::state::use_ui(|u| u.compose_inbox.len())();
    let sid_in = session_id.clone();
    use_effect(use_reactive!(|compose_len| {
        if compose_len == 0 {
            return;
        }
        let mut app = app;
        let mut text = text;
        let mine: Vec<String> = {
            let mut ui = app.ui.write();
            let (m, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut ui.compose_inbox).into_iter().partition(|(sid, _)| *sid == sid_in);
            ui.compose_inbox = rest;
            m.into_iter().map(|(_, t)| t).collect()
        };
        if !mine.is_empty() {
            let mut add: Vec<String> = Vec::new();
            for t in mine {
                let found = t
                    .trim()
                    .strip_prefix("@agent:")
                    .and_then(|short| app.sessions.read().iter().find(|s| s.id.ends_with(short)).map(MentionChip::agent));
                match found {
                    Some(chip) => {
                        let have = mentions.read().iter().find(|c| c.kind == chip.kind && c.value == chip.value).cloned();
                        let chip = have.unwrap_or_else(|| super::mentions::unique(&mentions.read(), chip));
                        if !text.read().contains(&chip.marked()) {
                            add.push(chip.marked());
                            mentions.write().push(chip);
                        }
                    }
                    None => add.push(t),
                }
            }
            if !add.is_empty() {
                let cur = text.read().clone();
                let sep = if cur.is_empty() || cur.ends_with(' ') || cur.ends_with('\n') { "" } else { " " };
                text.set(format!("{cur}{sep}{} ", add.join(" "))); bump(put_gen);
            }
            document::eval(&format!("setTimeout(() => document.getElementById('{input_id}')?.focus(), 30)"));
        }
    }));

    // A message taken back from the agent: back in this chat's box as it was
    // (its objects, images and files), ahead of whatever was being typed.
    let restore_len = crate::state::use_ui(|u| u.restore_inbox.len())();
    let sid_restore = session_id.clone();
    use_effect(use_reactive!(|restore_len| {
        if restore_len == 0 {
            return;
        }
        let Some(sid) = sid_restore.clone() else { return };
        let (mut app, mut text, mut mentions, mut at) = (app, text, mentions, attachments);
        let mine: Vec<crate::state::Queued> = {
            let mut ui = app.ui.write();
            let (m, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut ui.restore_inbox).into_iter().partition(|(s, _)| *s == sid);
            ui.restore_inbox = rest;
            m.into_iter().map(|(_, q)| q).collect()
        };
        for q in mine {
            let (t, chips) = super::mentions::to_edit(&q.text, &app.sessions.peek());
            let typed = text.peek().clone();
            text.set(if typed.trim().is_empty() { t.clone() } else { format!("{t}\n{typed}") }); bump(put_gen);
            for c in chips {
                if !mentions.peek().iter().any(|m| m.marked() == c.marked()) {
                    mentions.write().push(c);
                }
            }
            let mut all = q.attachments.clone();
            all.extend(at.peek().iter().cloned());
            at.set(all);
            let end = t.encode_utf16().count();
            document::eval(&format!("setTimeout(() => {{ const el = document.getElementById('{input_id}'); if (el) {{ el.focus(); el.setSelectionRange({end}, {end}); }} }}, 40)"));
        }
    }));

    // Focus when asked (Ctrl+L, new agent, opening a session).
    let focus = crate::state::use_ui(|u| u.focus_composer)();
    use_effect(use_reactive!(|focus| {
        let _ = focus;
        if primary {
            document::eval(&format!("setTimeout(() => document.getElementById('{input_id}')?.focus(), 30)"));
        }
    }));

    let sid_memo = session_id.clone();
    let sess = use_memo(move || {
        let id = sid_memo.as_ref()?;
        app.with_session(id, |s| SessInfo {
            agent: s.agent.clone(),
            model: s.model.clone(),
            mode: s.mode.clone(),
            permission: s.permission.clone(),
            effort: s.effort.clone(),
            fast: s.fast,
            ultracode: s.ultracode || s.effort.as_deref() == Some("ultracode"),
            worktree: matches!(s.environment, lary_core::Environment::Worktree { .. }),
            existing: match &s.environment {
                lary_core::Environment::Worktree { path, branch, .. } if !branch.starts_with("lary/") && !branch.starts_with("larrier/") => Some(path.clone()),
                _ => None,
            },
            usage: s.usage.clone(),
            context: super::chat::context_of(s),
            cost: super::chat::cost_of(s),
            messages: s.messages.len(),
            cwd: s.cwd(),
            account: s.account_id.clone(),
            run_as: s.run_as.clone(),
            fresh: s.messages.is_empty(),
        })
    });

    // Workspace file list for @-mentions (indexed in the background).
    let file_root: Option<String> = match &session_id {
        Some(_) => sess.read().as_ref().and_then(|s| s.cwd.clone()),
        None => app.draft.read().workspace.clone(),
    };
    let fr2 = file_root.clone();
    let file_index = use_resource(use_reactive!(|fr2| async move {
        let Some(root) = fr2 else { return Vec::new() };
        tokio::task::spawn_blocking(move || list_files(&root, 30_000)).await.unwrap_or_default()
    }));
    let fr3 = file_root.clone();
    let branch = use_resource(use_reactive!(|fr3| async move {
        let root = fr3?;
        tokio::task::spawn_blocking(move || lary_agents::git::current_branch(std::path::Path::new(&root))).await.ok().flatten()
    }));

    // Current selections: from the session, or the new-agent draft.
    let (agent, model, mode, worktree, existing, usage) = match &session_id {
        Some(_) => match sess.read().clone() {
            Some(s) => (s.agent, s.model, s.mode, s.worktree, s.existing, Some(s.usage)),
            None => return rsx! {},
        },
        None => {
            let d = app.draft.read();
            (d.agent.clone(), d.model.clone(), d.mode.clone(), d.worktree, d.existing_worktree.clone(), None)
        }
    };
    // Writing its reply; only background work left (commands, subagents)
    // counts as finished: a message then goes straight in.
    let running = session_id.as_ref().map(|id| app.replying(id)).unwrap_or(false);
    // Only its subagents are working: the agent itself waits on them, so
    // the box offers to send (into the turn), not to stop.
    let delegating = session_id.as_ref().is_some_and(|id| app.delegating.read().contains(id));
    let permission = match &session_id {
        Some(_) => sess.read().as_ref().and_then(|s| s.permission.clone()),
        None => app.draft.read().permission.clone(),
    };
    let effort = match &session_id {
        Some(_) => sess.read().as_ref().and_then(|s| s.effort.clone()),
        None => app.draft.read().effort.clone(),
    };
    // Claude Code's fast mode, kept with the chat (or the new chat's draft).
    let fast = match &session_id {
        Some(_) => sess.read().as_ref().is_some_and(|s| s.fast),
        None => app.draft.read().fast,
    };
    // Claude Code's Ultracode, the same way (an effort of `ultracode` from
    // before it was a switch counts as on).
    let ultracode = match &session_id {
        Some(_) => sess.read().as_ref().is_some_and(|s| s.ultracode),
        None => app.draft.read().ultracode,
    };
    // One of the agent's own agents the chat runs as (Claude Code's
    // `--agent`), chosen from @ before the first message.
    let (run_as, fresh) = match &session_id {
        Some(_) => sess.read().as_ref().map(|s| (s.run_as.clone(), s.fresh)).unwrap_or((None, false)),
        None => (app.draft.read().run_as.clone().filter(|_| agent == AgentKind::ClaudeCode), true),
    };
    // The agent to run as sits in the text as an object until the chat starts.
    let run_as_key = run_as.clone().filter(|_| fresh);
    let agent_ra = agent.clone();
    use_effect(use_reactive!(|run_as_key| {
        let (mut text, mut mentions) = (text, mentions);
        let Some(name) = run_as_key else { return };
        let chip = MentionChip::run_as(&name, &agent_ra);
        if text.peek().contains(&chip.marked()) {
            return;
        }
        let rest = text.peek().clone();
        mentions.write().retain(|c| c.kind != super::mentions::MentionKind::RunAs);
        text.set(format!("{} {}", chip.marked(), rest.trim_start())); bump(put_gen);
        mentions.write().push(chip);
    }));
    // The agent's own modes, e.g. Claude Code Auto / Manual / Plan …
    let groups = mode_view(&app, &agent, [mode.clone(), permission.clone()]);
    let plan_id = plan_option(&agent);
    let in_plan = plan_id.is_some() && groups.first().map(|g| Some(g.options[g.chosen].id) == plan_id).unwrap_or(false);
    let ctrl_enter = app.config.read().settings.send_with_ctrl_enter;
    let busy = app.config.read().settings.busy_send;
    // Running in the agent's own app: replies go there.
    let elsewhere = session_id.as_ref().map(|id| app.running_elsewhere(id)).unwrap_or(false);
    let placeholder = if home {
        "Plan, Build, / for commands, @ for context".to_string()
    } else if elsewhere {
        format!("Running in {} — reply there, or once it finishes", agent.display_name())
    } else {
        "Send follow-up".to_string()
    };
    let atts = attachments.read().clone();
    let chips_now = mentions.read().clone();
    let can_send = !elsewhere && (!text.read().trim().is_empty() || !atts.is_empty());
    let detected = app.detected.read().clone();
    let multi_now = multi.read().clone();
    // An empty box shows its placeholder in full: when that needs more than
    // the one-line box (a long notice, a narrow window) the box is two-line.
    // Measured again whenever the composer's width changes.
    let mut ph_tall = use_signal(|| false);
    let mut ph_task = use_signal(|| None::<dioxus::core::Task>);
    let ph = placeholder.clone();
    use_effect(use_reactive!(|ph| {
        let _ = &ph;
        let js = format!(
            r#"const el = document.getElementById('{input_id}'); if (!el) return;
            const c = window.__lmc || (window.__lmc = document.createElement('canvas').getContext('2d'));
            let last = null;
            const check = () => {{
              if (!el.isConnected) return;
              const box = el.closest('.composer');
              if (box && !box.classList.contains('tall')) el.dataset.cw = el.clientWidth;
              const w = parseFloat(el.dataset.cw || el.clientWidth);
              const cs = getComputedStyle(el);
              c.font = cs.fontStyle + ' ' + cs.fontWeight + ' ' + cs.fontSize + ' ' + cs.fontFamily;
              const over = w > 0 && c.measureText(el.placeholder || '').width > w - 14;
              if (over !== last) {{ last = over; dioxus.send(over); }}
            }};
            check();
            if (el.__phObs) el.__phObs.disconnect();
            el.__phObs = new ResizeObserver(() => requestAnimationFrame(check));
            el.__phObs.observe(el.closest('.composer-wrap') || el);
            await new Promise(() => {{}});"#
        );
        if let Some(t) = ph_task.write().take() {
            t.cancel();
        }
        let task = spawn(async move {
            let mut e = document::eval(&js);
            while let Ok(over) = e.recv::<bool>().await {
                if *ph_tall.peek() != over {
                    ph_tall.set(over);
                }
            }
        });
        ph_task.set(Some(task));
    }));
    // The box grows while what's in it needs more than a line; once it's
    // sent (queued, steered, cleared) it's one line again.
    let tall = home || (overflow() && !text.read().is_empty()) || (ph_tall() && text.read().is_empty()) || text.read().contains('\n') || !atts.is_empty();
    use_effect(move || {
        if text.read().is_empty() && *overflow.peek() {
            overflow.set(false);
        }
    });
    // The harness's logo: "Cursor Agent · Opus 5.5" is Cursor, whoever made the model.
    let model_logo_svg = agent_logo(&agent);
    // The account the chat runs as: what its Default is depends on it.
    let account_now: Option<String> = match &session_id {
        Some(_) => sess.read().as_ref().and_then(|s| s.account.clone()),
        None => app.draft.read().account_id.clone(),
    };
    let (model_text, effort_text) = model_display(&app, &agent, account_now.as_deref(), &model, &effort, fast, ultracode);

    // "@" mentions and "/" commands: one menu for the token typed just
    // before the caret, keyboard navigable, its pages opened in place.
    let text_now = text.read().clone();
    let caret = caret_at(&text_now, after());
    let is_dismissed = dismissed.read().as_deref() == Some(text_now.as_str());
    let tok = if is_dismissed { None } else { insert_menu::token(&text_now[..caret]) };
    // Where the menu is, as the token spells it (`/reasoning:`), and what's
    // searched there.
    let (stack, query): (Vec<Level>, String) = tok.as_ref().map(|(c, _, q)| insert_menu::path(*c, q)).unwrap_or_default();
    let fi = file_index.read();
    let ctx = insert_menu::Ctx {
            app: &app,
            files: fi.as_deref().unwrap_or(&[]),
            home,
            agent: &agent,
            current: session_id.as_deref(),
            fresh,
            model: model.as_deref(),
            effort: effort.as_deref(),
            plan: plan_id.is_some(),
            in_plan,
            mode_set: mode.is_some(),
            has_ask: agent.spec().mode_groups.first().and_then(|g| g.find("ask")).is_some(),
        };
    let page = tok.as_ref().map(|(c, _, _)| insert_menu::page(&ctx, *c, &query, &stack));
    // The + menu's rows, while it's open.
    let plus_items: Vec<Vec<Sugg>> = if plus_menu() { insert_menu::plus_items(&ctx) } else { Vec::new() };
    drop(fi);
    let menu_title = page.as_ref().and_then(|p| p.title.clone());
    let menu_open = page.as_ref().is_some_and(|p| !p.items.is_empty() || p.title.is_some());
    let suggs: Vec<Sugg> = page.map(|p| p.items).unwrap_or_default();
    let q_empty = tok.is_some() && query.is_empty();
    let hl_i = if suggs.is_empty() { 0 } else { hl().min(suggs.len() - 1) };
    let queued: Vec<crate::state::Queued> = session_id.as_ref().and_then(|id| app.queue.read().get(id).cloned()).unwrap_or_default();
    // What the agent is waiting on (a question, an approval, a plan), with
    // how many more wait behind it.
    let request = session_id.as_ref().and_then(|id| app.permissions.read().get(id).and_then(|v| Some((v.first()?.clone(), v.len() - 1))));

    // Copy-able helpers so every menu row and key handler can hold one.
    // Store a pick for mode group 0 (Session.mode) or 1 (Session.permission).
    let set_pick = move |group: usize, v: Option<String>, sid: Option<String>| {
        let mut app = app;
        match (&sid, group) {
            (Some(id), 0) => app.set_session_mode(id, v),
            (Some(id), _) => app.set_session_permission(id, v),
            (None, 0) => app.draft.write().mode = v,
            (None, _) => app.draft.write().permission = v,
        }
    };
    let set_mode = move |m: Option<String>, sid: Option<String>| set_pick(0, m, sid);
    let plan_k = plan_id;
    let agent_k: &'static lary_core::AgentSpec = agent.spec();
    let run_slash = move |cmd: &str, sid: Option<String>| {
        let mut app = app;
        match cmd {
            "/plan" => if let Some(p) = plan_k { set_mode(Some(p.to_string()), sid) },
            "/agent" => set_mode(None, sid),
            "/ask" => if agent_k.mode_groups.first().and_then(|g| g.find("ask")).is_some() { set_mode(Some("ask".into()), sid) },
            "/new" => app.new_agent(),
            "/fork" => if let Some(id) = &sid { app.fork(id, None) },
            "/export" => if let Some(id) = &sid { app.export(id, lary_formats::ExportFormat::LsfJsonl) },
            "/terminal" => if let Some(id) = &sid { app.open_in_terminal(id) },
            "/worktree" => { let mut d = app.draft.write(); d.worktree = true; d.existing_worktree = None; }
            "/local" => { let mut d = app.draft.write(); d.worktree = false; d.existing_worktree = None; }
            "/settings" => app.open_settings(SettingsTab::General),
            "/usage" => app.open_settings(SettingsTab::Usage),
            "/mcp" => {
                app.ui.write().customize_focus = Some((Some(lary_agents::harness::ItemKind::Mcp), Some(agent_k.kind.clone())));
                app.navigate(crate::state::View::Customize);
            }
            _ => {}
        }
    };
    // Who a chat that hasn't started runs as.
    let set_run_as = move |name: Option<String>, sid: Option<String>| {
        let mut app = app;
        match &sid {
            Some(id) => app.update_session(id, |s| s.run_as = name),
            None => app.draft.write().run_as = name,
        }
    };
    // Choose agent (+ model). On an existing session this ports it. Cursor
    // stores the model's default variant; an effort the new model doesn't
    // offer goes back to the default.
    let choose = move |k: AgentKind, m: Option<String>, sid: Option<String>| {
        let mut app = app;
        let (m, keep_effort) = match m {
            Some(id) => {
                let (id, _) = crate::agent_models::compose(&app, &k, &id, None, false);
                let efforts = crate::agent_models::choices(&app, &k).into_iter().find(|c| c.id == id).map(|c| c.efforts).unwrap_or_default();
                (Some(id), efforts)
            }
            None => (None, Vec::new()),
        };
        let fit = |e: Option<String>| e.filter(|e| keep_effort.contains(e));
        // Fast stays on only where the new model has it.
        let keep_fast = offers_fast(&app, &k, m.as_deref());
        match &sid {
            Some(id) => {
                let current = app.peek_session(id, |s| s.agent.clone());
                if current.as_ref() != Some(&k) {
                    app.port(id, k);
                }
                let e = app.peek_session(id, |s| s.effort.clone()).flatten();
                app.set_session_model(id, m.clone());
                app.set_session_effort(id, fit(e));
                if !keep_fast {
                    app.set_session_fast(id, false);
                }
            }
            None => {
                let mut d = app.draft.write();
                if d.agent != k {
                    d.mode = None;
                    d.permission = None;
                    d.account_id = None;
                }
                if !keep_fast {
                    d.fast = false;
                }
                d.agent = k;
                d.model = m;
                d.effort = fit(d.effort.clone());
            }
        }
    };
    // A context size (Cursor): the model runs with its parameters spelled
    // out, keeping its effort and speed.
    let set_context = move |ctx: String, sid: Option<String>| {
        let mut app = app;
        let (agent, model, effort) = match &sid {
            Some(id) => match app.peek_session(id, |s| (s.agent.clone(), s.model.clone(), s.effort.clone())) {
                Some(x) => x,
                None => return,
            },
            None => {
                let d = app.draft.read();
                (d.agent.clone(), d.model.clone(), d.effort.clone())
            }
        };
        let now = crate::agent_models::resolve(&app, &agent, model.as_deref(), effort.as_deref());
        let Some(family) = now.family.clone().or(now.model.clone()) else { return };
        let (m, _) = crate::agent_models::compose_with(&app, &agent, &family, now.effort.as_deref(), now.fast, Some(&ctx));
        match &sid {
            Some(id) => {
                app.set_session_model(id, Some(m));
                app.set_session_effort(id, None);
            }
            None => {
                let mut d = app.draft.write();
                d.model = Some(m);
                d.effort = None;
            }
        }
    };
    // Effort (and Cursor's speed) for the model in use: Cursor switches to
    // that variant (keeping a context picked), other agents keep the effort
    // beside the model.
    let set_effort = move |e: Option<String>, fast: bool, sid: Option<String>| {
        let mut app = app;
        let (agent, model, effort) = match &sid {
            Some(id) => match app.peek_session(id, |s| (s.agent.clone(), s.model.clone(), s.effort.clone())) {
                Some(x) => x,
                None => return,
            },
            None => {
                let d = app.draft.read();
                (d.agent.clone(), d.model.clone(), d.effort.clone())
            }
        };
        let now = crate::agent_models::resolve(&app, &agent, model.as_deref(), effort.as_deref());
        let Some(family) = now.family.clone().or(now.model.clone()) else { return };
        let (m, e) = crate::agent_models::compose_with(&app, &agent, &family, e.as_deref(), fast, now.context.as_deref());
        // Picking the agent's own default model and effort keeps following it.
        let model_changed = Some(m.as_str()) != now.model.as_deref() || model.is_some();
        let claude = lary_agents::request::takes_fast(&agent);
        match &sid {
            Some(id) => {
                if model_changed {
                    app.set_session_model(id, Some(m));
                }
                app.set_session_effort(id, e);
                if claude {
                    app.set_session_fast(id, fast);
                }
            }
            None => {
                let mut d = app.draft.write();
                if model_changed {
                    d.model = Some(m);
                }
                d.effort = e;
                if claude {
                    d.fast = fast;
                }
            }
        }
    };
    // Claude Code's Ultracode for the chat (or the new chat's draft).
    let set_ultracode = move |on: bool, sid: Option<String>| {
        let mut app = app;
        match &sid {
            Some(id) => app.set_session_ultracode(id, on),
            None => {
                let mut d = app.draft.write();
                d.ultracode = on;
                if d.effort.as_deref() == Some("ultracode") {
                    d.effort = None;
                }
            }
        }
    };
    // Apply a row of the @ / / menu: the token typed before the caret
    // becomes an object in the text, a command runs, a model or effort is
    // chosen, or a page of the menu opens.
    let apply = move |sg: Sugg, sid: Option<String>| {
        let (mut text, mentions) = (text, mentions);
        let mut hl = hl;
        // The text, where the token starts and where the caret is.
        let parts = move || {
            let t = text.peek().clone();
            let caret = caret_at(&t, *after.peek());
            let cut = insert_menu::token(&t[..caret]).map(|(_, at, _)| at).unwrap_or(caret);
            (t, cut, caret)
        };
        let put = move |chip: MentionChip| {
            let (mut text, mut mentions) = (text, mentions);
            let (t, cut, caret) = parts();
            let rest = &t[caret..];
            let sep = if rest.starts_with(char::is_whitespace) { "" } else { " " };
            let have = mentions.read().iter().find(|c| c.kind == chip.kind && c.value == chip.value).cloned();
            let chip = have.unwrap_or_else(|| super::mentions::unique(&mentions.read(), chip));
            text.set(format!("{}{}{sep}{rest}", &t[..cut], chip.marked())); bump(put_gen);
            // Objects whose tokens are gone from the text are dropped.
            let now = text.read().clone();
            mentions.write().retain(|c| now.contains(&c.marked()));
            if !mentions.read().iter().any(|c| c.kind == chip.kind && c.value == chip.value) {
                mentions.write().push(chip);
            }
        };
        // The token goes: what it chose happens instead.
        let drop_token = move || {
            let mut text = text;
            let (t, cut, caret) = parts();
            let left = format!("{}{}", &t[..cut], &t[caret..]);
            text.set(if left.trim().is_empty() { String::new() } else { left }); bump(put_gen);
        };
        // What the chat runs now (the menu may have changed it).
        let sid_now = sid.clone();
        let running = move || match &sid_now {
            Some(id) => app.peek_session(id, |s| (s.agent.clone(), s.model.clone(), s.effort.clone())),
            None => {
                let d = app.draft.peek();
                Some((d.agent.clone(), d.model.clone(), d.effort.clone()))
            }
        };
        match sg.act {
            SuggAct::Chip(chip) => put(chip),
            // A harness's session: read now, its conversation as context.
            SuggAct::Native(info) => {
                spawn(async move {
                    match tokio::task::spawn_blocking(move || crate::native_sessions::context_chip(&info)).await {
                        Ok(Ok(chip)) => put(chip),
                        Ok(Err(e)) => app.toast_err(format!("Couldn't read that session: {e:#}")),
                        Err(_) => {}
                    }
                });
            }
            SuggAct::Lary(cmd) => {
                drop_token();
                run_slash(cmd, sid.clone());
            }
            SuggAct::RunAs(name, kind) => {
                // One agent to run as: picking another replaces it.
                let old: Vec<MentionChip> = mentions.read().iter().filter(|c| c.kind == super::mentions::MentionKind::RunAs).cloned().collect();
                for c in old {
                    let t = text.read().replace(&format!("{} ", c.marked()), "").replace(&c.marked(), "");
                    text.set(t); bump(put_gen);
                }
                put(MentionChip::run_as(&name, &kind));
                set_run_as(Some(name), sid.clone());
            }
            SuggAct::Open(level) => {
                // The page opens in the same menu, its path written in place
                // of what was typed to find it, so typing now searches it.
                let (t, cut, caret) = parts();
                let trig = t[cut..].chars().next().unwrap_or('@');
                let (mut stack, _) = insert_menu::path(trig, &t[cut + trig.len_utf8()..caret]);
                stack.push(level);
                text.set(format!("{}{trig}{}{}", &t[..cut], insert_menu::path_text(&stack), &t[caret..])); bump(put_gen);
                hl.set(0);
            }
            SuggAct::Attach => {
                drop_token();
                app.attach_files(attachments);
            }
            SuggAct::Model(id) => {
                drop_token();
                if let Some((agent, _, _)) = running() {
                    choose(agent, id, sid.clone());
                }
            }
            SuggAct::Effort(e) => {
                drop_token();
                if let Some((agent, m, cur)) = running() {
                    let fast = crate::agent_models::resolve(&app, &agent, m.as_deref(), cur.as_deref()).fast;
                    set_effort(e, fast, sid.clone());
                }
            }
        }
        // Back in the box, the caret where it was (after what went in).
        document::eval(&format!(
            "setTimeout(() => {{ const el = document.getElementById('{input_id}'); if (el) {{ el.focus(); const cps = [...el.value]; const p = cps.slice(0, Math.max(0, cps.length - {})).join('').length; el.selectionStart = el.selectionEnd = p; }} }}, 10)",
            *after.peek()
        ));
    };
    // A + menu row: a page opens in the @ / / menu, its path written where
    // that menu reads it (an @ page at the caret, a / page first in the
    // message); anything else is done as the menu does it.
    let plus_pick = move |sg: Sugg, sid: Option<String>| {
        let mut text = text;
        match &sg.act {
            SuggAct::Open(_) => {
                let t = text.peek().clone();
                let caret = caret_at(&t, *after.peek());
                let token = sg.cmd.clone();
                let (new, at) = if token.starts_with('/') {
                    let rest = t.trim_start();
                    (format!("{token}{}{rest}", if rest.is_empty() { "" } else { " " }), token.len())
                } else {
                    let (a, b) = t.split_at(caret);
                    let sep = if a.is_empty() || a.ends_with(char::is_whitespace) { "" } else { " " };
                    (format!("{a}{sep}{token}{b}"), a.len() + sep.len() + token.len())
                };
                // The caret right after the path, counted from the end.
                let after_n = new[at..].chars().count();
                let mut after = after;
                after.set(after_n);
                text.set(new);
                bump(put_gen);
                document::eval(&format!(
                    "setTimeout(() => {{ const el = document.getElementById('{input_id}'); if (el) {{ el.focus(); const cps = [...el.value]; const p = cps.slice(0, Math.max(0, cps.length - {after_n})).join('').length; el.selectionStart = el.selectionEnd = p; }} }}, 10)"
                ));
            }
            _ => apply(sg, sid),
        }
    };
    // One page back in the @ / / menu: the last step off its path.
    let menu_back = move || {
        let (mut text, mut hl) = (text, hl);
        let t = text.peek().clone();
        let caret = caret_at(&t, *after.peek());
        if let Some((trig, cut, q)) = insert_menu::token(&t[..caret]) {
            let (mut stack, _) = insert_menu::path(trig, &q);
            stack.pop();
            text.set(format!("{}{trig}{}{}", &t[..cut], insert_menu::path_text(&stack), &t[caret..]));
            bump(put_gen);
        }
        hl.set(0);
    };
    // Read where the caret is (after keys and clicks that move it).
    let sync_caret = move || {
        spawn(async move {
            let js = format!("const el = document.getElementById('{input_id}'); return el ? [...el.value.slice(el.selectionEnd)].length : 0;");
            if let Ok(n) = document::eval(&js).join::<usize>().await {
                if *after.peek() != n {
                    after.set(n);
                }
            }
        });
    };
    let do_send = move |sid: Option<String>, how: Option<BusySend>| {
        let mut app = app;
        let mut q_edit = q_edit;
        let mut text = text;
        let mut mentions = mentions;
        let mut at = attachments;
        let typed = text.read().clone();
        let a = at.read().clone();
        let chips = mentions.read().clone();
        let cwd = match &sid {
            Some(id) => app.peek_session(id, |s| s.cwd()).flatten(),
            None => app.draft.read().workspace.clone(),
        };
        // Objects become what the agent reads: a leading /skill, @paths, and
        // context blocks for chats and the diff.
        let t = super::mentions::expand(&app, &chips, &typed, cwd.as_deref());
        // Only the agent to run as: nothing to send yet.
        if t.trim().is_empty() && a.is_empty() {
            return;
        }
        // Claude Code's own sign-in commands aren't for the model: they run
        // in a terminal, as this chat's account.
        let run_agent = match &sid {
            Some(id) => app.peek_session(id, |s| (s.agent.clone(), s.account_id.clone())),
            None => {
                let d = app.draft.read();
                Some((d.agent.clone(), d.account_id.clone()))
            }
        };
        if let Some((AgentKind::ClaudeCode, acc_id)) = run_agent.filter(|_| a.is_empty()) {
            if let cmd @ ("/login" | "/logout") = t.trim() {
                let acc = {
                    let cfg = app.config.peek();
                    acc_id.as_deref().and_then(|i| cfg.account(i)).or_else(|| cfg.default_account(&AgentKind::ClaudeCode)).cloned()
                };
                text.set(String::new()); bump(put_gen);
                mentions.set(Vec::new());
                crate::keep::set_input(&crate::keep::key(sid.as_deref()), crate::keep::Input::default());
                match (cmd, acc) {
                    ("/login", Some(acc)) => app.sign_in(&acc),
                    (_, acc) => {
                        let line = crate::state::as_account(&AgentKind::ClaudeCode, acc.as_ref(), &format!("claude {cmd}"));
                        let home = dirs::home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| ".".into());
                        match crate::state::open_terminal(&home, &line) {
                            Ok(()) => app.toast(format!("{cmd} runs in the terminal, for {}", acc.map(|a| format!("“{}”", a.label)).unwrap_or_else(|| "your current login".into()))),
                            Err(e) => app.toast_err(format!("Could not open a terminal: {e}")),
                        }
                    }
                }
                return;
            }
        }
        text.set(String::new()); bump(put_gen);
        at.set(Vec::new());
        mentions.set(Vec::new());
        let editing = q_edit.read().clone();
        // Sent: nothing is kept for this box any more. Done now, before the
        // view moves on to the new chat (which would list what the New Agent
        // box still kept as a draft); editing a queued message keeps the
        // message set aside, which goes back in the box below.
        if editing.is_none() {
            crate::keep::set_input(&crate::keep::key(sid.as_deref()), crate::keep::Input::default());
        }
        if let Some((qid, draft, draft_atts, draft_chips)) = editing {
            q_edit.set(None);
            if let Some(id) = &sid {
                app.queue_update(id, qid, t, a);
            }
            text.set(draft); bump(put_gen);
            at.set(draft_atts);
            mentions.set(draft_chips);
            return;
        }
        let agents = multi.read().clone();
        if sid.is_none() && agents.len() > 1 {
            // Multitask: the same prompt on several agents, side by side.
            let mut keep = app.draft.read().clone();
            for k in agents {
                {
                    let mut d = app.draft.write();
                    d.agent = k;
                    d.model = None;
                    d.mode = keep.mode.clone();
                    d.permission = keep.permission.clone();
                    d.run_as = keep.run_as.clone();
                }
                app.send(None, t.clone(), a.clone());
            }
            // What was picked for this prompt (@ an agent to run as, a /
            // mode) went with it; the box starts clear.
            keep.run_as = None;
            keep.mode = None;
            *app.draft.write() = keep;
            app.toast("Started the prompt on every selected agent");
            return;
        }
        // A prompt of this chat opened for editing and left as it was closes:
        // the chat moved on. One with changes stays open.
        let unchanged_edit = {
            let ed = app.editing.peek();
            ed.msg.is_some() && !ed.dirty() && sid.is_some() && ed.session == sid
        };
        if unchanged_edit {
            app.set_edit(None);
        }
        match (&sid, how) {
            (Some(id), Some(h)) if app.replying(id) => app.send_while_busy(id, t, a, h),
            _ => app.send(sid, t, a),
        }
    };
    // Put the draft back and stop editing a queued message.
    let cancel_edit = move || {
        let mut q_edit = q_edit;
        let editing = q_edit.read().clone();
        if let Some((_, draft, draft_atts, draft_chips)) = editing {
            let (mut text, mut at, mut mentions) = (text, attachments, mentions);
            q_edit.set(None);
            text.set(draft); bump(put_gen);
            at.set(draft_atts);
            mentions.set(draft_chips);
        }
    };
    // Load a queued message into the box to edit; what was typed waits.
    let start_edit = move |q: crate::state::Queued| {
        let (mut text, mut at, mut q_edit, mut mentions) = (text, attachments, q_edit, mentions);
        let kept = q_edit.read().clone().map(|(_, d, da, dc)| (d, da, dc)).unwrap_or_else(|| (text.read().clone(), at.read().clone(), mentions.read().clone()));
        q_edit.set(Some((q.id, kept.0, kept.1, kept.2)));
        // Its objects back as objects, not the text the agent reads.
        let (t, chips) = super::mentions::to_edit(&q.text, &app.sessions.peek());
        text.set(t); bump(put_gen);
        mentions.set(chips);
        at.set(q.attachments.clone());
        document::eval(&format!("setTimeout(() => {{ const el = document.getElementById('{input_id}'); if (el) {{ el.focus(); el.selectionStart = el.selectionEnd = el.value.length; }} }}, 30)"));
    };
    let sid_send = session_id.clone();
    let sid_key = session_id.clone();
    let sid_input = session_id.clone();
    let first_group = groups.first().cloned();
    let suggs_k = suggs.clone();
    let back_k = !stack.is_empty() && q_empty;
    let sid_stop = session_id.clone();

    let workspaces = app.config.read().workspaces.clone();
    let ws_now = app.draft.read().workspace.clone();
    let ws_label = ws_now
        .as_ref()
        .map(|p| std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or(p.clone()))
        .unwrap_or_else(|| "Home".into());
    let is_repo = branch.read().clone().flatten().is_some();
    // The environment chip: this PC, or the worktree a chat runs in.
    let env_text = if !worktree || !is_repo {
        "This PC".to_string()
    } else if let Some(p) = &existing {
        std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| p.clone())
    } else if session_id.is_some() {
        "Worktree".to_string()
    } else {
        "New worktree".to_string()
    };
    let env_folder = match &session_id {
        Some(_) => sess.read().as_ref().and_then(|s| s.cwd.clone()),
        None => ws_now.clone(),
    };
    // Projects matching the search in the project menu.
    let pj_q = pj_query.read().trim().to_lowercase();
    let pj_shown: Vec<lary_core::Workspace> = workspaces
        .iter()
        .filter(|w| pj_q.is_empty() || w.name.to_lowercase().contains(&pj_q) || w.path.to_lowercase().contains(&pj_q))
        .cloned()
        .collect();

    // The agent + model picker menu.
    let picker_menu = rsx! {
        ModelPicker {
            open: model_menu,
            up: !home,
            agent: agent.clone(),
            model: model.clone(),
            effort: effort.clone(),
            fast,
            ultracode,
            onultracode: {
                let sid = session_id.clone();
                move |on: bool| set_ultracode(on, sid.clone())
            },
            account: match &session_id {
                Some(_) => sess.read().as_ref().and_then(|s| s.account.clone()),
                None => app.draft.read().account_id.clone(),
            },
            onpick: {
                let sid = session_id.clone();
                move |(k, m): (AgentKind, Option<String>)| {
                    model_menu.set(false);
                    choose(k, m, sid.clone());
                }
            },
            onchoose: {
                let sid = session_id.clone();
                move |(k, m): (AgentKind, Option<String>)| choose(k, m, sid.clone())
            },
            oneffort: {
                let sid = session_id.clone();
                move |(e, fast): (Option<String>, bool)| set_effort(e, fast, sid.clone())
            },
            oncontext: {
                let sid = session_id.clone();
                move |ctx: String| set_context(ctx, sid.clone())
            },
            onaccount: {
                let sid = session_id.clone();
                move |acc: String| match &sid {
                    Some(id) => app.switch_account(id, acc),
                    None => app.draft.write().account_id = Some(acc),
                }
            },
        }
    };

    rsx! {
        div { class: "composer-wrap",
            ondragover: move |e| { e.prevent_default(); if !dragging() { dragging.set(true); } },
            ondragleave: move |_| dragging.set(false),
            ondrop: move |e| {
                e.prevent_default();
                dragging.set(false);
                let mut at = attachments;
                for f in e.files() {
                    let p = f.path().to_string_lossy().to_string();
                    if !p.is_empty() {
                        at.write().push(crate::state::attachment_for_path(&p));
                    }
                }
            },
            if home {
                div { class: "row", style: "gap: 2px; margin: 0 0 8px 4px;",
                    div { class: "menu-anchor",
                        button { class: "env-chip", onclick: move |_| { pj_query.set(String::new()); ws_menu.set(true); },
                            if let Some(w) = ws_now.as_deref().and_then(|p| app.config.read().project_for(p).cloned()) {
                                super::projects::ProjectMark { icon: w.icon.clone(), color: w.color.clone(), size: 14 }
                            } else if ws_now.is_some() {
                                Icon { i: I::Folder, size: 14, stroke: 1.5 }
                            } else {
                                {
                                    let h = app.config.read().home_project();
                                    rsx! { super::projects::ProjectMark { icon: h.icon.clone(), color: h.color.clone(), size: 14, home: true } }
                                }
                            }
                            span { "{ws_label}" }
                            Icon { i: I::ChevronDown, size: 12 }
                        }
                        Dropdown { open: ws_menu, up: false, class: "pj-menu".to_string(),
                            div { class: "menu-search",
                                Icon { i: I::Search, size: 13 }
                                input {
                                    placeholder: "Search projects",
                                    value: "{pj_query}",
                                    autofocus: true,
                                    spellcheck: "false",
                                    oninput: move |e| pj_query.set(e.value()),
                                    onkeydown: {
                                        let first = pj_shown.first().map(|w| w.path.clone());
                                        move |e: KeyboardEvent| {
                                            if e.key() == Key::Enter {
                                                e.prevent_default();
                                                if let Some(p) = &first {
                                                    ws_menu.set(false);
                                                    app.pick_project(Some(p.clone()));
                                                }
                                            }
                                        }
                                    },
                                }
                            }
                            for w in pj_shown.clone() {
                                MenuItem {
                                    key: "{w.id}",
                                    label: w.name.clone(),
                                    title: Some(short_path(&w.path)),
                                    lead: rsx! { super::projects::ProjectMark { icon: w.icon.clone(), color: w.color.clone(), size: 14 } },
                                    checked: ws_now.as_deref() == Some(w.path.as_str()),
                                    onclick: {
                                        let p = w.path.clone();
                                        move |_| {
                                            ws_menu.set(false);
                                            app.pick_project(Some(p.clone()));
                                        }
                                    },
                                }
                            }
                            if pj_shown.is_empty() && !pj_q.is_empty() {
                                div { class: "menu-empty", "No projects match" }
                            }
                            if !pj_shown.is_empty() || !pj_q.is_empty() {
                                div { class: "menu-sep" }
                            }
                            MenuItem { label: app.config.read().home_project().name, checked: ws_now.is_none(), title: Some("Chats without a project folder".to_string()),
                                lead: { let h = app.config.read().home_project(); rsx! { super::projects::ProjectMark { icon: h.icon.clone(), color: h.color.clone(), size: 14, home: true } } },
                                onclick: move |_| { ws_menu.set(false); app.pick_project(None); } }
                            MenuItem { label: "New project".to_string(), icon: Some(I::Plus), title: Some("Pick a folder to work in".to_string()),
                                onclick: move |_| { ws_menu.set(false); app.edit_project(None); } }
                            MenuItem { label: "Manage projects".to_string(), icon: Some(I::Settings),
                                onclick: move |_| { ws_menu.set(false); app.open_settings(SettingsTab::Workspaces); } }
                        }
                    }
                    EnvPicker { open: env_menu, worktree, is_repo, session: false, label: env_text.clone(), folder: env_folder.clone(), existing: existing.clone() }
                    div { class: "grow" }
                    if is_repo {
                        BranchPicker { folder: ws_now.clone(), current: branch.read().clone().flatten(), new_tree: worktree && existing.is_none(), existing: existing.clone() }
                    }
                }
            }
            if menu_open {
                div { class: "menu mention-menu in flip-up",
                    // A page opened from the first: its way back on top.
                    if let Some(t) = menu_title.clone() {
                        button { class: "menu-item mm-back", title: "Back (\u{2190})",
                            onmousedown: move |e| { e.prevent_default(); menu_back(); },
                            span { class: "ic", Icon { i: I::ChevronLeft, size: 14 } }
                            span { class: "ellipsis", "{t}" }
                        }
                        div { class: "menu-sep" }
                    }
                    if suggs.is_empty() {
                        // The harnesses' sessions take a moment to find.
                        if menu_title.as_deref() == Some("Sessions") && crate::native_sessions::FOUND.read().is_none() {
                            div { class: "menu-empty", "Looking for sessions…" }
                        } else {
                            div { class: "menu-empty", "Nothing matches" }
                        }
                    }
                    {
                        // Headings only where results of several kinds mix.
                        let heads = menu_title.is_none() && !q_empty;
                        let mut last_group = "";
                        rsx! {
                            for (i, sg) in suggs.iter().enumerate() {
                                {
                                    let show_head = heads && sg.group != last_group;
                                    last_group = sg.group;
                                    let sg2 = sg.clone();
                                    let sid = session_id.clone();
                                    let two = !sg.desc.is_empty();
                                    let cls = format!("menu-item mm-row{}{}", if two { " two" } else { "" }, if i == hl_i { " hl" } else { "" });
                                    rsx! {
                                        if show_head { div { class: "menu-label", "{sg.group}" } }
                                        button { class: "{cls}",
                                            onmouseenter: move |_| hl.set(i),
                                            onmousedown: move |e| { e.prevent_default(); apply(sg2.clone(), sid.clone()); },
                                            span { class: "ic",
                                                if let Some(svg) = sg.logo { Logo { svg, size: 14 } } else { Icon { i: sg.icon, size: 14 } }
                                            }
                                            if two {
                                                span { class: "mm-text",
                                                    span { class: "t", "{sg.label}" }
                                                    span { class: "d", "{sg.desc}" }
                                                }
                                            } else {
                                                span { class: "ellipsis", "{sg.label}" }
                                            }
                                            if !sg.sub.is_empty() { span { class: "sub", "{sg.sub}" } }
                                            if !sg.cmd.is_empty() { span { class: "kb", "{sg.cmd}" } }
                                            if sg.on { span { class: "check", Icon { i: I::Check, size: 13 } } }
                                            if sg.opens() { span { class: "sub-arrow", Icon { i: I::ChevronRight, size: 13 } } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // One row of pills above the box (running agents and terminals,
            // the queue, the changes), the card one of them opened over it.
            if let Some(sid) = session_id.clone() {
                div { class: "row above-composer",
                    style { {super::tasks::CSS} }
                    super::chat::DockPills { id: sid, card: dock }
                    if !queued.is_empty() {
                        button { class: if dock() == Some(super::tasks::DockCard::Queue) { "pill-btn tk-chip queue-pill on" } else { "pill-btn tk-chip queue-pill" },
                            title: "Messages waiting for the agent",
                            onclick: move |_| dock.set(if dock() == Some(super::tasks::DockCard::Queue) { None } else { Some(super::tasks::DockCard::Queue) }),
                            Icon { i: I::List, size: 13 }
                            span { "Queued " span { class: "n", "{queued.len()}" } }
                        }
                    }
                    if !queued.is_empty() && dock() == Some(super::tasks::DockCard::Queue) {
                    div { class: "tk-card queue-card",
                        div { class: "tk-card-head",
                            span { class: "tk-ic", Icon { i: I::List, size: 13 } }
                            span { class: "ttl", "{queued.len()} Queued" }
                            span { class: "grow" }
                            button { class: "icon-btn", title: "Collapse", onclick: move |_| dock.set(None), Icon { i: I::Minus, size: 13 } }
                        }
                        div { class: "tk-card-list queue-list",
                        for (qi, q) in queued.clone().into_iter().enumerate() {
                            {
                                let sid = session_id.clone().unwrap_or_default();
                                let editing = q_edit.read().as_ref().map(|e| e.0) == Some(q.id);
                                let over = q_over() == Some(qi) && q_drag().is_some_and(|d| d != qi);
                                let thumb = q.attachments.iter().find(|a| matches!(a, Part::Image { .. })).and_then(crate::state::image_src);
                                let files = q.attachments.iter().filter(|a| matches!(a, Part::File { .. })).count();
                                let (s1, s2, s3, s4) = (sid.clone(), sid.clone(), sid.clone(), sid.clone());
                                let (q1, q2) = (q.clone(), q.clone());
                                let mut cls = String::from("queue-row");
                                if editing { cls.push_str(" editing"); }
                                if over { cls.push_str(" over"); }
                                if q_drag() == Some(qi) { cls.push_str(" dragging"); }
                                rsx! {
                                    div { key: "{q.id}", class: "{cls}", draggable: "true",
                                        ondragstart: move |e| { e.stop_propagation(); q_drag.set(Some(qi)); },
                                        ondragover: move |e| { e.prevent_default(); e.stop_propagation(); if q_over() != Some(qi) { q_over.set(Some(qi)); } },
                                        ondrop: move |e| {
                                            e.prevent_default();
                                            e.stop_propagation();
                                            if let Some(from) = q_drag() { app.queue_move(&s1, from, qi); }
                                            q_drag.set(None);
                                            q_over.set(None);
                                        },
                                        ondragend: move |_| { q_drag.set(None); q_over.set(None); },
                                        span { class: "grip", Icon { i: I::Grip, size: 12 } }
                                        if let Some(src) = thumb { img { class: "q-thumb", src: "{src}" } }
                                        else if files > 0 { span { class: "q-file", Icon { i: I::Paperclip, size: 12 } } }
                                        span { class: "t", dir: "auto", title: "{super::mentions::split_mentions(&q.text).0}",
                                            super::mentions::PromptText { text: q.text.clone() }
                                        }
                                        div { class: "q-acts",
                                            if running {
                                                button { class: "q-steer", title: "Send it into the running turn",
                                                    onclick: move |_| app.queue_send(&s2, q1.id, BusySend::Steer),
                                                    "Steer" Icon { i: I::CornerDownLeft, size: 12 }
                                                }
                                            }
                                            button { class: "icon-btn sm", title: "Edit", onclick: move |_| start_edit(q2.clone()), Icon { i: I::Pencil, size: 13 } }
                                            button { class: "icon-btn sm", title: "Remove from queue",
                                                onclick: move |_| { if editing { cancel_edit(); } app.queue_remove(&s3, q.id); },
                                                Icon { i: I::Trash, size: 13 }
                                            }
                                            // Waiting with the agent stopped (or after a restart): sent as is.
                                            button { class: "icon-btn sm", title: if running { "Stop the agent and send this now" } else { "Send this now" },
                                                onclick: move |_| app.queue_send(&s4, q.id, BusySend::Interrupt),
                                                Icon { i: I::Send, size: 13 }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    }
                    }
                }
            }
            // Asked just above the box, where it is answered: never in the chat.
            if let (Some((req, more)), Some(sid)) = (request, session_id.clone()) {
                super::request::RequestCard { key: "{req.id}", session_id: sid, request: req, more }
            }
            if dragging() {
                div { class: "drop-zone", "Drop files or images to attach" }
            }
            div { class: format!("composer{}{}", if tall { " tall" } else { "" }, if home { " home-c" } else { "" }),
                if !atts.is_empty() {
                    div { class: "thumb-row",
                        for (i, a) in atts.iter().enumerate() {
                            match a {
                                Part::Image { .. } => rsx! {
                                    div { key: "{i}", class: "thumb", title: "Image",
                                        if let Some(src) = crate::state::image_src(a) {
                                            img { src: "{src}", onclick: { let s2 = src.clone(); move |_| app.ui.write().lightbox = Some(s2.clone()) } }
                                        } else {
                                            Icon { i: I::Image, size: 20 }
                                        }
                                        button { class: "x", onclick: move |_| { let mut at = attachments; at.write().remove(i); }, Icon { i: I::X, size: 11 } }
                                    }
                                },
                                Part::File { path, text, .. } => rsx! {
                                    span { key: "{i}", class: "file-pill", title: "{path}",
                                        Icon { i: if text.is_some() { I::Lines } else { I::Paperclip }, size: 12 }
                                        span { class: "ellipsis", if text.is_some() { "{path}" } else { "{short_path(path)}" } }
                                        button { class: "x", onclick: move |_| { let mut at = attachments; at.write().remove(i); }, Icon { i: I::X, size: 11 } }
                                    }
                                },
                                _ => rsx! {},
                            }
                        }
                    }
                }
                // One grid for both layouts so the text box is never re-created
                // (and never loses focus) when the composer grows.
                div { class: "composer-row cgrid",
                    div { class: "c-plus",
                        PlusMenu { open: plus_menu, items: plus_items.clone(),
                            onpick: {
                                let sid = session_id.clone();
                                move |sg: Sugg| plus_pick(sg, sid.clone())
                            },
                        }
                        ConfigMenu { session_id: session_id.clone(), agent: agent.clone(), groups: groups.clone(),
                            onpick: { let sid = session_id.clone(); move |(g, v): (usize, Option<String>)| set_pick(g, v, sid.clone()) } }
                        if q_edit.read().is_some() {
                            span { class: "edit-badge", title: "Editing a queued message",
                                Icon { i: I::Pencil, size: 12 }
                                button { class: "x", title: "Cancel editing (Esc)", onclick: move |_| cancel_edit(), Icon { i: I::X, size: 11 } }
                            }
                        }
                    }
                    // The text box over a colored copy of its text: objects
                    // (@file, /command, @chat...) show as pills in place.
                    div { class: "tok-field c-text-wrap",
                    super::mentions::TokenBackdrop { text: text(), chips: chips_now.clone() }
                    textarea {
                        id: "{input_id}",
                        class: "c-text tok-input",
                        dir: "auto",
                        // Spelling is Lary's own (underlined in the copy behind).
                        spellcheck: "false",
                        rows: if home { "3" } else { "1" },
                        placeholder: "{placeholder}",
                        // Before value: the box reads it when the value arrives.
                        "data-gen": "{put_gen}",
                        value: "{text}",
                        onkeyup: move |_| sync_caret(),
                        onclick: move |_| sync_caret(),
                        oninput: move |e| {
                            hl.set(0);
                            let v = e.value();
                            if v.is_empty() {
                                overflow.set(false);
                                after.set(0);
                            }
                            sync_caret();
                            // Deleting the agent to run as runs the chat as the agent itself.
                            let gone = mentions.read().iter().any(|c| c.kind == super::mentions::MentionKind::RunAs && !v.contains(&c.marked()));
                            if gone {
                                mentions.write().retain(|c| c.kind != super::mentions::MentionKind::RunAs);
                                set_run_as(None, sid_input.clone());
                            }
                            text.set(v);
                            // Measure against the one-line width so the layout
                            // doesn't flip back and forth.
                            let js = format!(
                                r#"const el = document.getElementById('{input_id}'); if (!el) return false;
                                const box = el.closest('.composer');
                                if (box && !box.classList.contains('tall')) el.dataset.cw = el.clientWidth;
                                const w = parseFloat(el.dataset.cw || el.clientWidth);
                                const c = window.__lmc || (window.__lmc = document.createElement('canvas').getContext('2d'));
                                const cs = getComputedStyle(el);
                                c.font = cs.fontStyle + ' ' + cs.fontWeight + ' ' + cs.fontSize + ' ' + cs.fontFamily;
                                return el.value.includes('\n') || c.measureText(el.value).width > w - 14;"#
                            );
                            let seq = measure_seq() + 1;
                            measure_seq.set(seq);
                            spawn(async move {
                                if let Ok(b) = document::eval(&js).join::<bool>().await {
                                    if *measure_seq.peek() == seq && overflow() != b {
                                        overflow.set(b);
                                    }
                                }
                            });
                        },
                        onkeydown: move |e| {
                            if menu_open {
                                let n = suggs_k.len();
                                match e.key() {
                                    Key::ArrowDown if n > 0 => { e.prevent_default(); hl.set((hl_i + 1) % n); return; }
                                    Key::ArrowUp if n > 0 => { e.prevent_default(); hl.set((hl_i + n - 1) % n); return; }
                                    Key::Escape => { e.prevent_default(); dismissed.set(Some(text.read().clone())); return; }
                                    Key::Enter | Key::Tab if n > 0 && !e.modifiers().shift() => {
                                        e.prevent_default();
                                        apply(suggs_k[hl_i].clone(), sid_key.clone());
                                        return;
                                    }
                                    // → opens the page a row leads to; ← (or
                                    // deleting with nothing typed) goes back.
                                    Key::ArrowRight if n > 0 && suggs_k[hl_i].opens() => {
                                        e.prevent_default();
                                        apply(suggs_k[hl_i].clone(), sid_key.clone());
                                        return;
                                    }
                                    Key::ArrowLeft | Key::Backspace if back_k => { e.prevent_default(); menu_back(); return; }
                                    _ => {}
                                }
                            }
                            if let Some(g) = first_group.as_ref().filter(|g| g.options.len() > 1 && e.key() == Key::Tab && e.modifiers().shift()) {
                                // Shift+Tab cycles the agent's modes (Auto → Manual → …).
                                e.prevent_default();
                                set_mode(pick_value(g, (g.chosen + 1) % g.options.len()), sid_key.clone());
                                return;
                            }
                            if e.key() == Key::Escape && q_edit.read().is_some() {
                                e.prevent_default();
                                cancel_edit();
                                return;
                            }
                            if e.key() == Key::Enter {
                                let m = e.modifiers();
                                let cmd = m.ctrl() || m.meta();
                                // With Ctrl+Enter to send, Ctrl+Shift+Enter is the other way.
                                let (primary, other) = if ctrl_enter { (cmd && !m.shift(), cmd && m.shift()) } else { (!m.shift() && !cmd, cmd && !m.shift()) };
                                if primary || other {
                                    e.prevent_default();
                                    let how = running.then(|| if other { busy.alternate() } else { busy });
                                    do_send(sid_key.clone(), how);
                                }
                            }
                        },
                    }
                    }
                    div { class: "menu-anchor c-model",
                        button { class: if model_menu() { "picker open" } else { "picker" }, title: "{agent.display_name()}",
                            onclick: move |_| { model_query.set(String::new()); model_menu.set(true); },
                            if let Some(svg) = model_logo_svg { Logo { svg, size: 14 } }
                            span { class: "lb", "{model_text}" }
                            if !effort_text.is_empty() { span { class: "lb sub eff", "{effort_text}" } }
                            span { class: "chev", Icon { i: I::ChevronDown, size: 12 } }
                        }
                        {picker_menu}
                    }
                    if q_edit.read().is_some() {
                        button { class: "send-btn ready c-send", title: "Save the queued message (Enter) · Esc cancels",
                            onclick: move |_| do_send(sid_send.clone(), None),
                            Icon { i: I::Check, size: 15, stroke: 2.4 }
                        }
                    } else if running && can_send {
                        div { class: "send-split c-send",
                            button { class: "send-btn ready", title: "{busy.label()} (Enter)",
                                onclick: { let sid = sid_send.clone(); move |_| do_send(sid.clone(), Some(busy)) },
                                Icon { i: I::ArrowUp, size: 15, stroke: 2.2 }
                            }
                            div { class: "menu-anchor",
                                button { class: if send_menu() { "send-more open" } else { "send-more" }, title: "Other ways to send",
                                    onclick: move |_| send_menu.set(true),
                                    Icon { i: I::ChevronDown, size: 12 }
                                }
                                Dropdown { open: send_menu, up: true, right: true,
                                    div { class: "menu-label", "The agent is working" }
                                    for b in BusySend::ALL {
                                        {
                                            let sid = sid_send.clone();
                                            let kb = if b == busy { "Enter" } else if b == busy.alternate() { if ctrl_enter { "Ctrl+Shift+Enter" } else { "Ctrl+Enter" } } else { "" };
                                            rsx! {
                                                button { key: "{b:?}", class: "menu-item send-way",
                                                    onclick: move |e| { e.stop_propagation(); send_menu.set(false); do_send(sid.clone(), Some(b)); },
                                                    span { class: "muted", Icon { i: match b { BusySend::Steer => I::CornerDownLeft, BusySend::Queue => I::List, BusySend::Interrupt => I::Stop }, size: 13 } }
                                                    span { class: "sw-t",
                                                        span { "{b.label()}" }
                                                        span { class: "sub", "{b.description()}" }
                                                    }
                                                    if !kb.is_empty() { span { class: "kb", {crate::platform::keys(kb)} } }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if elsewhere {
                        // Working in the agent's own app: shown as working,
                        // but stopped (and replied to) there.
                        button { class: "send-btn stop c-send", disabled: true, title: "Running in {agent.display_name()} — stop it there",
                            Icon { i: I::Stop, size: 10 }
                        }
                    } else if running && !delegating {
                        button { class: "send-btn stop c-send", title: "Stop (Ctrl+.)",
                            onclick: move |_| if let Some(id) = &sid_stop { app.stop_reply(id) },
                            Icon { i: I::Stop, size: 10 }
                        }
                    } else {
                        button { class: if can_send { "send-btn ready c-send" } else { "send-btn c-send" }, disabled: !can_send, title: "Send (Enter)",
                            onclick: move |_| do_send(sid_send.clone(), None),
                            Icon { i: I::ArrowUp, size: 15, stroke: 2.2 }
                        }
                    }
                }
            }
            if home {
                div { class: "row", style: "gap: 6px; margin: 10px 0 0 2px; flex-wrap: wrap;",
                    button {
                        class: if in_plan { "pill-btn active-blue" } else { "pill-btn" },
                        disabled: plan_id.is_none(),
                        title: if plan_id.is_none() { "This agent has no plan mode" } else { "" },
                        onclick: move |_| set_mode(if in_plan { None } else { plan_id.map(String::from) }, None),
                        "Plan New Idea"
                        span { class: "faint", style: "font-size: var(--ui-xs);", "⇧Tab" }
                    }
                    div { class: "menu-anchor",
                        button {
                            class: if multi_now.len() > 1 { "pill-btn active-blue" } else { "pill-btn" },
                            onclick: move |_| multi_menu.set(true),
                            "Multitask"
                            if multi_now.len() > 1 { span { "· {multi_now.len()} agents" } }
                        }
                        Dropdown { open: multi_menu, up: false,
                            div { class: "menu-label", "Run the prompt on several agents at once" }
                            for spec in lary_core::agent::runnable().filter(|s| app.config.read().agent(&s.kind).enabled && (s.binaries.is_empty() || detected.iter().any(|d| d.kind == s.kind && d.installed()))) {
                                {
                                    let k = spec.kind.clone();
                                    let on = multi_now.contains(&k);
                                    let logo = agent_logo(&k);
                                    rsx! {
                                        button { key: "{k.id()}", class: "menu-item",
                                            onclick: move |e| {
                                                e.stop_propagation();
                                                let mut v = multi.write();
                                                if let Some(i) = v.iter().position(|x| *x == k) { v.remove(i); } else { v.push(k.clone()); }
                                            },
                                            span { class: "lg", if let Some(svg) = logo { Logo { svg, size: 14 } } }
                                            span { "{spec.name}" }
                                            if on { span { class: "check", Icon { i: I::Check, size: 13 } } }
                                        }
                                    }
                                }
                            }
                            div { class: "menu-sep" }
                            MenuItem { label: "Clear".to_string(), onclick: move |_| { multi.set(Vec::new()); multi_menu.set(false); } }
                        }
                    }
                }
            } else {
                div { class: "below-composer",
                    if let Some(b) = branch.read().clone().flatten() {
                        span { class: "env-chip", style: "cursor: default;", title: "Current branch", Icon { i: I::GitBranch, size: 13, stroke: 1.5 } "{b}" }
                    }
                    EnvPicker { open: env_menu, worktree, is_repo, session: true, label: env_text.clone(), folder: env_folder.clone(), existing: existing.clone() }
                    div { class: "grow" }
                    super::meters::PlanRing {
                        agent: agent.clone(),
                        account_id: sess.read().as_ref().and_then(|s| s.account.clone()),
                        usage: usage.clone(),
                        cost: sess.read().as_ref().and_then(|s| s.cost),
                    }
                    if let Some(id) = session_id.clone() {
                        super::meters::ContextRing {
                            session_id: id,
                            agent: agent.clone(),
                            context: sess.read().as_ref().and_then(|s| s.context),
                            messages: sess.read().as_ref().map(|s| s.messages).unwrap_or(0),
                        }
                    }
                }
            }
            if home {
                div { style: "position: fixed; bottom: 22px; left: var(--sidebar-w, 300px); right: 0; text-align: center; color: var(--fg-3); font-size: var(--ui-sm); pointer-events: none;",
                    "{TIPS[tip_idx]}"
                }
            }
        }
    }
}

/// Agents that can be picked: enabled and installed (API agents need a
/// provider), plus the one in use.
pub(super) fn pickable_agents(app: &App, current: &AgentKind) -> Vec<(AgentKind, String, String)> {
    let cfg = app.config.read();
    let detected = app.detected.read();
    let mut out: Vec<(AgentKind, String, String)> = Vec::new();
    for spec in lary_core::agent::runnable() {
        let det = detected.iter().find(|d| d.kind == spec.kind);
        let api = spec.binaries.is_empty();
        let installed = api || det.map(|d| d.installed()).unwrap_or(false);
        let usable = if spec.protocol == Protocol::HttpChat { !cfg.accounts_for(&spec.kind).is_empty() } else { installed };
        if !(cfg.agent(&spec.kind).enabled && usable) && spec.kind != *current {
            continue;
        }
        let sub = if api { "API".to_string() } else { det.and_then(|d| d.version.clone()).map(|v| format!("v{v}")).unwrap_or_default() };
        out.push((spec.kind.clone(), spec.name.to_string(), sub));
    }
    for c in cfg.custom_agents.iter() {
        out.push((AgentKind::Custom(c.id.clone()), c.name.clone(), "custom".into()));
    }
    out
}

/// A row of the model picker.
#[derive(Clone, PartialEq)]
struct PickRow {
    /// What picking stores (`None`: the default); for Cursor, a family.
    id: Option<String>,
    label: String,
    note: String,
    meta: String,
    tip: String,
    /// Model id for its maker's logo.
    logo_id: Option<String>,
}

/// The picker's rows for an agent: its default, then the models shown in
/// Lary's picker, or every model it offers when `all` (search).
fn pick_rows(app: &App, kind: &AgentKind, account: Option<&str>, all: bool) -> Vec<PickRow> {
    use crate::agent_models as am;
    let mut rows = Vec::new();
    if let Some(list) = listed_models(app, kind) {
        rows.push(PickRow { id: None, label: "Auto".into(), note: "Default".into(), meta: String::new(), tip: "The default model".into(), logo_id: None });
        for m in list.into_iter().filter(|m| m != "default" && m != "auto") {
            let (label, note, meta, tip) = model_row_text(&Some(m.clone()));
            rows.push(PickRow { id: Some(m.clone()), label, note, meta, tip, logo_id: Some(m) });
        }
        return rows;
    }
    // The default row says what it is: Lary's default, or the agent's own.
    let r = am::resolve_for(app, kind, account, None, None);
    let mut def_note: Vec<String> = r.model.as_deref().map(|m| am::short_name(app, kind, r.family.as_deref().unwrap_or(m))).into_iter().collect();
    def_note.extend(r.effort.as_deref().map(lary_agents::models::effort_label));
    let whose = if r.model_from_agent { format!("What {} runs for this account when no model is picked, as it says itself", kind.display_name()) } else { "Your default for this agent in Lary".to_string() };
    rows.push(PickRow { id: None, label: "Default".into(), note: def_note.join(" · "), meta: String::new(), tip: whose, logo_id: r.model.clone() });
    let choices = if all { am::choices(app, kind) } else { am::picker_choices(app, kind) };
    for c in choices {
        let (_, reg_note, meta, reg_tip) = model_row_text(&Some(c.id.clone()));
        let mut note: Vec<String> = Vec::new();
        if let Some(e) = &c.endpoint {
            note.push(format!("via {e}"));
        } else if c.added || c.custom {
            note.push("Custom".into());
        }
        if let Some(n) = c.note.clone().filter(|n| n.len() < 40) {
            note.push(n);
        } else if !reg_note.is_empty() && reg_note != "Default" && !c.id.contains('/') {
            note.push(reg_note);
        }
        let meta = if meta.is_empty() { c.context.map(lary_core::models::tokens_short).unwrap_or_default() } else { meta };
        let tip = if c.efforts.is_empty() { reg_tip } else { format!("{reg_tip}
Effort: {}", c.efforts.iter().map(|e| lary_agents::models::effort_label(e)).collect::<Vec<_>>().join(", ")) };
        rows.push(PickRow { id: Some(c.id.clone()), label: c.name.trim_start_matches("Claude ").to_string(), note: note.join(" · "), meta, tip, logo_id: Some(c.id) });
    }
    rows
}

/// Agent + model picker. One list: the favorites first, then every model
/// each harness offers, by harness, each row just its name; while it
/// scrolls, a rail of the harnesses shows over its left edge (a click takes
/// the list there); typing searches them all. Beside it, a card on the
/// model the pointer is on (or the one in use): its context and plan, its
/// reasoning and options, and its place in the favorites. Fixed size so it
/// never jumps.
#[component]
fn ModelPicker(
    open: Signal<bool>,
    up: bool,
    agent: AgentKind,
    model: Option<String>,
    effort: Option<String>,
    /// Claude Code's fast mode is on for the chat.
    fast: bool,
    /// Claude Code's Ultracode is on for the chat.
    ultracode: bool,
    onultracode: EventHandler<bool>,
    /// The account the chat runs as (None: the agent's default).
    account: Option<String>,
    onpick: EventHandler<(AgentKind, Option<String>)>,
    /// Switch to a model and keep the menu open (a switch turned in it).
    onchoose: EventHandler<(AgentKind, Option<String>)>,
    oneffort: EventHandler<(Option<String>, bool)>,
    oncontext: EventHandler<String>,
    onaccount: EventHandler<String>,
) -> Element {
    let app = use_app();
    let mut query = use_signal(String::new);
    // The model the card shows: the one the pointer was on last (agent,
    // model), else the one in use.
    let mut shown = use_signal(|| None::<(AgentKind, Option<String>)>);
    // Each time the pointer leaves or comes back: a pending "back to the
    // model in use" only goes ahead if nothing happened since.
    let mut away = use_signal(|| 0u64);
    // Each row entered: only the last one, rested on, is shown.
    let mut rest = use_signal(|| 0u64);
    let is_open = open();
    let agents = pickable_agents(&app, &agent);
    {
        let (ks, in_chat, acct) = (agents.iter().map(|(k, _, _)| k.clone()).collect::<Vec<_>>(), agent.clone(), account.clone());
        use_effect(use_reactive!(|is_open| {
            if !is_open {
                return;
            }
            query.set(String::new());
            shown.set(None);
            // Every harness's list, each read again when a few minutes old
            // (the chat's for its own account).
            for k in &ks {
                let a = if *k == in_chat { acct.clone() } else { None };
                app.refresh_models_for(k, a.as_deref());
            }
            document::eval(GRAIN_JS);
            document::eval(PICKER_JS);
        }));
    }
    let q = query.read().trim().to_lowercase();
    let acct_for = |k: &AgentKind| if *k == agent { account.clone() } else { None };
    // The family in use (Cursor stores a variant of it).
    let now = crate::agent_models::resolve_for(&app, &agent, account.as_deref(), model.as_deref(), effort.as_deref());
    let family = now.family.clone().or(now.model.clone());
    let in_use = |k: &AgentKind, row: &Option<String>| -> bool {
        *k == agent
            && match (row, &model) {
                (None, None) => true,
                (Some(r), Some(m)) => r == m || family.as_deref() == Some(r.as_str()),
                _ => false,
            }
    };
    let favorites = app.config.read().settings.favorite_models.clone();
    let name_of = |k: &AgentKind| agents.iter().find(|(a, _, _)| a == k).map(|(_, n, _)| n.clone()).unwrap_or_else(|| k.display_name().to_string());
    // The favorites, first: each with the harness that runs it.
    let fav_rows: Vec<(AgentKind, PickRow)> = favorites
        .iter()
        .filter(|f| agents.iter().any(|(k, _, _)| *k == f.agent))
        .map(|f| {
            let row = pick_rows(&app, &f.agent, acct_for(&f.agent).as_deref(), true).into_iter().find(|r| r.id.as_deref() == Some(f.model.as_str())).unwrap_or_else(|| PickRow {
                id: Some(f.model.clone()),
                label: f.model.clone(),
                note: String::new(),
                meta: String::new(),
                tip: f.model.clone(),
                logo_id: Some(f.model.clone()),
            });
            (f.agent.clone(), row)
        })
        .collect();
    // Every harness's models (search: everything each offers, matching).
    let sections: Vec<(AgentKind, String, String, Vec<PickRow>)> = agents
        .iter()
        .map(|(k, name, sub)| {
            let rows = pick_rows(&app, k, acct_for(k).as_deref(), !q.is_empty());
            let rows: Vec<PickRow> = if q.is_empty() {
                rows
            } else {
                let agent_hit = name.to_lowercase().contains(&q);
                rows.into_iter().filter(|r| agent_hit || r.label.to_lowercase().contains(&q) || r.id.clone().unwrap_or_default().to_lowercase().contains(&q)).collect()
            };
            (k.clone(), name.clone(), sub.clone(), rows)
        })
        .filter(|(_, _, _, rows)| !rows.is_empty())
        .collect();
    let first_hit = sections.first().and_then(|(k, _, _, rows)| rows.first().map(|r| (k.clone(), r.id.clone())));
    let typed = query.read().trim().to_string();
    let cur_name = name_of(&agent);
    // A row the pointer rests on takes the card (a tenth of a second): one
    // only passed over on the way to the card doesn't.
    let hover = move |k: AgentKind, id: Option<String>| {
        let mut gen = rest;
        *gen.write() += 1;
        let g = *gen.peek();
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(110)).await;
            let mut s = shown;
            if *rest.peek() == g && s.peek().as_ref() != Some(&(k.clone(), id.clone())) {
                s.set(Some((k, id)));
            }
        });
    };
    // The card's model.
    let (dk, did) = shown().unwrap_or_else(|| (agent.clone(), model.clone().or_else(|| family.clone()).filter(|_| model.is_some())));
    rsx! {
        Dropdown { open, up, right: true, class: "model-picker",
          // Left (the card included), the card shows the model in use again,
          // a moment later: on the way to the card from a row below its foot
          // the pointer is outside for a moment, and comes back in time.
          div { class: "mp-wrap",
            onmouseenter: move |_| *away.write() += 1,
            onmouseleave: move |_| {
                *away.write() += 1;
                let gen = *away.peek();
                spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                    if *away.peek() == gen && shown.peek().is_some() {
                        shown.set(None);
                    }
                });
            },
            div { class: "mp-search",
                input {
                    placeholder: "Search models",
                    value: "{query}",
                    autofocus: true,
                    spellcheck: "false",
                    oninput: move |e| query.set(e.value()),
                    onkeydown: {
                        let (first, cur) = (first_hit.clone(), agent.clone());
                        move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                e.prevent_default();
                                match &first {
                                    Some((k, id)) if !query.read().trim().is_empty() => onpick.call((k.clone(), id.clone())),
                                    _ => {
                                        let t = query.read().trim().to_string();
                                        if !t.is_empty() {
                                            onpick.call((cur.clone(), Some(t)));
                                        }
                                    }
                                }
                            }
                        }
                    },
                }
            }
            div { class: "mp-body",
                div { class: "mp-list",
                    if !fav_rows.is_empty() && q.is_empty() {
                        div { class: "mp-group", "data-sec": "fav",
                            span { class: "gi", Icon { i: I::Star, size: 12, stroke: 1.6 } }
                            "Favorites"
                        }
                        for (k, row) in fav_rows.clone() {
                            {
                                let (k1, k2, m1, m2) = (k.clone(), k.clone(), row.id.clone(), row.id.clone());
                                // Another harness's: which one runs it.
                                let note = if k == agent { String::new() } else { name_of(&k) };
                                rsx! {
                                    PickRowItem { key: "fav-{k.id()}-{row.id.clone().unwrap_or_default()}",
                                        agent: k.clone(), row: PickRow { note, meta: String::new(), ..row.clone() },
                                        checked: in_use(&k, &row.id),
                                        onpick: move |_| onpick.call((k1.clone(), m1.clone())),
                                        onhover: move |_| hover(k2.clone(), m2.clone()),
                                    }
                                }
                            }
                        }
                    }
                    for (k, name, _, rows) in sections.iter().cloned() {
                        div { key: "h-{k.id()}", class: "mp-group", "data-sec": "{k.id()}",
                            span { class: "gi", if let Some(svg) = agent_logo(&k) { Logo { svg, size: 12 } } else { Icon { i: I::Bot, size: 12 } } }
                            "{name}"
                        }
                        for row in rows {
                            {
                                let (k1, k2, m1, m2) = (k.clone(), k.clone(), row.id.clone(), row.id.clone());
                                // A row is its name; only Default says what it runs.
                                let note = if row.id.is_none() { row.note.clone() } else { String::new() };
                                rsx! {
                                    PickRowItem { key: "{k.id()}-{row.id.clone().unwrap_or_else(|| \"default\".into())}",
                                        agent: k.clone(), row: PickRow { note, meta: String::new(), ..row.clone() },
                                        checked: in_use(&k, &row.id),
                                        onpick: move |_| onpick.call((k1.clone(), m1.clone())),
                                        onhover: move |_| hover(k2.clone(), m2.clone()),
                                    }
                                }
                            }
                        }
                    }
                    if !q.is_empty() {
                        if sections.is_empty() {
                            div { class: "mp-empty", "No models match." }
                        }
                        {
                            let k = agent.clone();
                            let t = typed.clone();
                            rsx! {
                                button { class: "menu-item mp-row mp-use",
                                    onclick: move |_| onpick.call((k.clone(), Some(t.clone()))),
                                    span { class: "lg", Icon { i: I::CornerDownLeft, size: 13 } }
                                    span { class: "mp-name", span { class: "mp-label", "Use “{typed}”" } span { class: "mp-note", "with {cur_name}" } }
                                }
                            }
                        }
                    }
                }
            }
            // The providers: a panel of their own beside the picker, shown
            // only while the list scrolls (the picker's script), the one in
            // view lit; a click takes the list there.
            if q.is_empty() && sections.len() + usize::from(!fav_rows.is_empty()) > 1 {
                div { class: "mp-rail", onmouseenter: move |_| *rest.write() += 1,
                    if !fav_rows.is_empty() {
                        button { class: "mp-tab", "data-sec": "fav", title: "Favorites",
                            Icon { i: I::Star, size: 16, stroke: 1.5 }
                        }
                    }
                    for (k, name, _, _) in sections.iter().cloned() {
                        button { key: "{k.id()}", class: "mp-tab", "data-sec": "{k.id()}", title: "{name}",
                            if let Some(svg) = agent_logo(&k) { Logo { svg, size: 16 } } else { Icon { i: I::Bot, size: 15 } }
                        }
                    }
                }
            }
            // Reaching the card: a row only passed over on the way stays out.
            div { onmouseenter: move |_| *rest.write() += 1,
            ModelCard {
                agent: dk,
                model: did,
                chat_agent: agent.clone(),
                chat_model: model.clone(),
                chat_family: family.clone(),
                effort: now.effort.clone(),
                chosen_effort: effort.is_some(),
                fast: now.fast || fast,
                ultracode,
                context: now.context.clone(),
                account: account.clone(),
                onpick, onchoose, oneffort, oncontext, onaccount, onultracode,
            }
            }
          }
        }
    }
}

/// Lary's grain: ordered (Bayer) dither drawn at the screen's own pixels and
/// shown at exactly that size, so every dot is whole and in line; the ink is
/// CSS's, so it follows the theme. Run once at start (and again by the
/// picker, harmlessly), so nothing of it arrives late:
///
/// - the model card's corner: a mask, densest at the top right and thinning
///   out, drawn again for a screen of another scale;
/// - the reasoning bar's dots, drawn by the bar on a canvas: along the
///   fill, none for its first stretch, then denser up to the knob (a lower
///   level lighter), on a grid that moves with the knob, snapped to whole
///   screen pixels, the sparsest dots lined up in rows. A new level stirs
///   the dots along the knob's way (a few shift a cell and slide back, fewer
///   each step); still, nothing is drawn again.
pub(crate) const GRAIN_JS: &str = r#"
if (!window.__laryGrain) {
  // Dots sit on a grid with a cell of gap all round (every other cell, in
  // rows counted from the middle one), so they're always single dots at the
  // same heights, never dashes or zig-zags. How dense the grain is decides
  // which grid points are inked, in this order in each 4 × 4 block of the
  // grid: a sparse grid on the same rows, then those rows fill, then the
  // rows between.
  const order = [0, 4, 1, 5, 8, 12, 9, 13, 2, 6, 3, 7, 10, 14, 11, 15];
  const m4 = (n) => ((n % 4) + 4) % 4;
  const on = (d, c, k) => d > (order[m4(k) * 4 + m4(c)] + 0.5) / 16;
  const cell = (dpr) => Math.max(2, Math.round(2 * dpr));
  window.__laryGrain = () => {
    const dpr = window.devicePixelRatio || 1, root = document.documentElement;
    if (root.__grain === dpr) return;
    root.__grain = dpr;
    const s = cell(dpr), cols = Math.floor(200 * dpr / s), rows = Math.floor(80 * dpr / s);
    const c = document.createElement('canvas'); c.width = cols * s; c.height = rows * s;
    const g = c.getContext('2d'); g.fillStyle = '#000';
    // From the top right corner: its grid starts there.
    for (let k = 0; 2 * k < rows; k++) for (let n = 0; 2 * n < cols; n++) {
      const i = cols - 1 - 2 * n, j = 2 * k;
      const x = (i + 0.5) / cols, y = (j + 0.5) / rows;
      if (on(Math.pow(Math.max(0, 1 - Math.hypot(1 - x, y * 1.7)), 1.5) * 1.1, n, k)) g.fillRect(i * s, j * s, s, s);
    }
    root.style.setProperty('--mc-corner', 'url(' + c.toDataURL() + ')');
    root.style.setProperty('--mc-corner-size', (c.width / dpr) + 'px ' + (c.height / dpr) + 'px');
  };
  // A dot's random pick for one step of the stir: the same all through the
  // step, so a stirred dot holds still between steps.
  const rnd = (a, b, c) => {
    let h = Math.imul(a + 1, 374761393) ^ Math.imul(b + 7, 668265263) ^ Math.imul(c + 13, 1274126177);
    h = Math.imul(h ^ (h >>> 13), 1274126177);
    return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
  };
  // The stir a new level gives the bar: this long from the pick, in steps
  // of this long, fewer dots each step.
  const STIR = 700, STEP = 80;
  // One bar: its grid hangs from the knob, so the dots travel with it.
  // Along the fill: clear for its first stretch, then denser up to the
  // knob, where a higher level is a full grid and a lower one lighter.
  // While the knob moves to a new level, a few dots along its way shift a
  // cell and slide back, fewer each step, then the bar is still. Drawn only
  // when something changed.
  const draw = (sl, now) => {
    const cv = sl.querySelector('canvas.mc-dots'), knob = sl.querySelector('.knob'); if (!cv || !knob) return;
    const dpr = window.devicePixelRatio || 1, r = sl.getBoundingClientRect();
    if (!r.width) return;
    const W = Math.round(r.width * dpr), H = Math.round(r.height * dpr);
    const kx = Math.round((knob.getBoundingClientRect().left - r.left) * dpr);
    const ink = getComputedStyle(sl).getPropertyValue('--accent').trim();
    const still = document.querySelector('.app.no-motion') || matchMedia('(prefers-reduced-motion: reduce)').matches;
    const st = sl.__dots || (sl.__dots = {});
    if (st.kx != null && kx !== st.kx && !still && (st.at == null || now - st.moved > 160)) { st.from = st.kx; st.at = now; }
    if (st.kx != null && kx !== st.kx) st.moved = now;
    const t = st.at == null ? Infinity : now - st.at;
    const f = t < STIR ? Math.pow(1 - t / STIR, 1.2) : 0;
    const step = f > 0 ? Math.floor(t / STEP) : -1;
    if (f === 0) st.at = null;
    if (st.kx === kx && st.W === W && st.H === H && st.ink === ink && st.step === step) return;
    Object.assign(st, { kx, W, H, ink, step });
    if (cv.width !== W || cv.height !== H) { cv.width = W; cv.height = H; cv.style.width = (W / dpr) + 'px'; cv.style.height = (H / dpr) + 'px'; }
    const g = cv.getContext('2d'); g.clearRect(0, 0, W, H); g.fillStyle = ink;
    // Whole cells; the grid's rows from the middle one, a clear row kept
    // above and below; its columns from the band around the knob.
    const s = cell(dpr), rows = Math.floor(H / s), oy = Math.floor((H - rows * s) / 2), mid = Math.floor(rows / 2);
    const end = kx - Math.round(2 * dpr);
    const level = Math.max(0, Math.min(1, (kx - 2 * dpr) / Math.max(1, W - 18 * dpr)));
    const peak = 0.55 + 0.45 * level;
    const a = Math.min(st.from ?? kx, kx), b = Math.max(st.from ?? kx, kx);
    const ks = [];
    for (let k = -Math.floor(mid / 2); k <= Math.floor(mid / 2); k++) { const j = mid + 2 * k; if (j >= 1 && j <= rows - 2) ks.push([k, j]); }
    for (let n = 0; end - (2 * n + 2) * s >= 0; n++) {
      const x = end - (2 * n + 2) * s, u = 1 - ((2 * n + 1.5) * s) / Math.max(1, end);
      const d = peak * Math.pow(Math.max(0, (u - 0.08) / 0.92), 1.1);
      if (d <= 0) break;
      // How near the knob's way, in cells: the stir is there.
      const off = x < a ? (a - x) / s : x > b ? (x - b) / s : 0;
      const p = f > 0 ? 0.45 * f * Math.exp(-off / 6) : 0;
      for (const [k, j] of ks) {
        if (!on(d, n, k)) continue;
        let xx = x, jj = j;
        if (p > 0 && rnd(n, k + 64, step) < p) {
          xx = Math.max(0, Math.min(end - s, x + (Math.floor(rnd(k + 64, n, step + 101) * 3) - 1) * s));
          // (Never into the clear row above or below.)
          jj = Math.min(rows - 2, Math.max(1, j + Math.floor(rnd(n + 31, k + 64, step + 211) * 3) - 1));
        }
        g.fillRect(xx, oy + jj * s, s, s);
      }
    }
  };
  // While a bar is on screen (the picker open), each frame looks whether it
  // moved; with none left, it stops. One loop at a time.
  window.__laryDots = () => {
    const now = performance.now();
    for (const sl of document.querySelectorAll('.mc-slider')) draw(sl, now);
    if (window.__dotsOn) return;
    window.__dotsOn = true;
    const tick = (now) => {
      const bars = document.querySelectorAll('.mc-slider');
      if (!bars.length) { window.__dotsOn = false; return; }
      for (const sl of bars) draw(sl, now);
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  };
  addEventListener('resize', () => window.__laryGrain());
}
window.__laryGrain();
"#;

/// The picker's script: each time it opens, the model in use is brought
/// into view; the rail of harnesses follows the list as it scrolls, with the
/// one in view lit (a click on an icon glides the list there); the card
/// sits beside the picker where there's room (right, left, else above or
/// below); and the reasoning bar's dots are drawn (see [`GRAIN_JS`]).
const PICKER_JS: &str = r#"
requestAnimationFrame(() => requestAnimationFrame(() => {
  const p = document.querySelector('.menu.model-picker'); if (!p) return;
  const list = p.querySelector('.mp-list'), rail = p.querySelector('.mp-rail');
  // The card never covers the picker: on its right where it fits across,
  // else its left, moved up into the window if it would run past the
  // bottom; else above or below it, whichever has more room, moved in
  // sideways, and scrolling inside that room when it's taller. Again each
  // time the menu is placed (its style), the card changes (its height) or the
  // window resizes.
  const place = () => {
    const card = p.querySelector('.mp-card'); if (!card || !p.isConnected) return;
    const r = p.getBoundingClientRect(), w = card.offsetWidth || 304, h = card.scrollHeight, g = 8, pad = 8, W = innerWidth, H = innerHeight;
    // The window's own title bar draws over everything: the room starts below it.
    const top = (document.querySelector('.menubar')?.getBoundingClientRect().bottom || 0) + pad;
    const inX = (x) => Math.min(Math.max(x, pad), W - pad - w) - x, inY = (y) => Math.max(Math.min(y, H - pad - h), top) - y;
    let side, dx = 0, dy = 0, max = 0;
    if (r.right + g + w <= W - pad) { side = 'right'; dy = inY(r.top); }
    else if (r.left - g - w >= pad) { side = 'left'; dy = inY(r.top); }
    else {
      const up = r.top - g - top, down = H - pad - r.bottom - g;
      side = up >= down ? 'above' : 'below';
      dx = inX(r.right - w);
      if (h > Math.max(up, down)) max = Math.max(up, down);
    }
    if (!card.classList.contains(side)) { card.classList.remove('left', 'right', 'above', 'below'); card.classList.add(side); }
    card.classList.toggle('capped', max > 0);
    // The rail of harnesses: beside the picker on the side away from the
    // card, else over the list's edge when the window has no room.
    const rail = p.querySelector('.mp-rail');
    if (rail) {
      const rw = 44 + 6, roomL = r.left - rw >= pad, roomR = r.right + rw <= W - pad;
      const at = side !== 'left' && roomL ? 'left' : side !== 'right' && roomR ? 'right' : 'inside';
      rail.classList.toggle('to-right', at === 'right');
      rail.classList.toggle('inside', at === 'inside');
    }
    for (const [k, v] of [['--mc-dx', Math.round(dx) + 'px'], ['--mc-dy', Math.round(dy) + 'px'], ['--mc-max', max > 0 ? Math.floor(max) + 'px' : 'none']]) if (card.style.getPropertyValue(k) !== v) card.style.setProperty(k, v);
  };
  place();
  window.__laryDots && window.__laryDots();
  if (!p.__place) {
    p.__place = true;
    const later = () => requestAnimationFrame(place);
    new MutationObserver(later).observe(p, { attributes: true, attributeFilter: ['style'] });
    const card = p.querySelector('.mp-card');
    if (card) new MutationObserver(later).observe(card, { childList: true, subtree: true, characterData: true });
    const onResize = () => { if (!p.isConnected) return removeEventListener('resize', onResize); place(); };
    addEventListener('resize', onResize);
  }
  if (!list) return;
  // The rail (looked up each time: a search drops it and brings it back):
  // the harness in view, lit.
  const spy = () => {
    const rail = p.querySelector('.mp-rail'); if (!rail) return;
    const heads = [...list.querySelectorAll('.mp-group[data-sec]')];
    const top = list.getBoundingClientRect().top + 8;
    let cur = heads[0] && heads[0].dataset.sec;
    for (const h of heads) { if (h.getBoundingClientRect().top <= top) cur = h.dataset.sec; else break; }
    // At the very bottom, the last harness.
    if (list.scrollTop + list.clientHeight >= list.scrollHeight - 2 && heads.length) cur = heads[heads.length - 1].dataset.sec;
    for (const b of rail.querySelectorAll('[data-sec]')) {
      const on = b.dataset.sec === cur;
      if (on !== b.classList.contains('on')) { b.classList.toggle('on', on); if (on) b.scrollIntoView({ block: 'nearest', behavior: 'smooth' }); }
    }
  };
  if (!list.__spy) {
    list.__spy = true;
    let due = false;
    list.addEventListener('scroll', () => {
      // Scrolled by the user: the rail shows, and goes a moment after the
      // list stops (unless the pointer is on it).
      if (!p.__quiet) {
        if (!p.classList.contains('scrolling')) { place(); p.classList.add('scrolling'); }
        clearTimeout(p.__hide);
        p.__hide = setTimeout(() => p.classList.remove('scrolling'), 1400);
      }
      if (!due) { due = true; requestAnimationFrame(() => { due = false; spy(); }); }
    }, { passive: true });
    p.addEventListener('click', (e) => {
      const b = e.target.closest && e.target.closest('.mp-rail [data-sec]'); if (!b) return;
      const h = list.querySelector('.mp-group[data-sec="' + b.dataset.sec + '"]'); if (!h) return;
      // The headers stick, so where one is says nothing: the section's first
      // model (which doesn't) does, less the header above it.
      let n = h.nextElementSibling; while (n && !n.classList.contains('mp-row')) n = n.nextElementSibling;
      const top = n ? n.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop - h.offsetHeight : 0;
      list.scrollTo({ top: Math.max(0, top), behavior: 'smooth' });
    });
    new MutationObserver(() => requestAnimationFrame(spy)).observe(list, { childList: true, subtree: true });
  }
  // Opened: the model in use in sight (that scroll is Lary's, so no rail).
  p.__quiet = true;
  const on = list.querySelector('.mp-row.checked');
  if (on) on.scrollIntoView({ block: 'nearest' });
  setTimeout(() => { p.__quiet = false; }, 150);
  spy();
}));
"#;

/// The card's account list, opened: its search takes the typing, and its keys
/// are its own (the picker's would close the picker or move through the
/// models): Escape closes just the list, the arrows go through the field and
/// the accounts, Enter in the field picks the first that matches.
const ACCT_JS: &str = r#"
requestAnimationFrame(() => {
  const pop = document.querySelector('.mc-acct-pop'); if (!pop) return;
  const q = pop.querySelector('.mc-acct-q');
  if (q) q.focus();
  if (pop.__wired) return;
  pop.__wired = true;
  pop.addEventListener('keydown', (e) => {
    e.stopPropagation();
    const items = [q, ...pop.querySelectorAll('.mc-acct-row')].filter(Boolean);
    const i = items.indexOf(document.activeElement);
    if (e.key === 'Escape') {
      e.preventDefault();
      const b = document.querySelector('.mc-acct-btn');
      if (b) { b.click(); b.focus(); }
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const n = items.length; if (!n) return;
      items[((i < 0 ? 0 : i) + (e.key === 'ArrowDown' ? 1 : -1) + n) % n].focus();
    } else if (e.key === 'Enter' && document.activeElement === q) {
      e.preventDefault();
      const first = pop.querySelector('.mc-acct-row'); if (first) first.click();
    }
  });
});
"#;

/// The card beside the picker: the model the pointer is on (or the one in
/// use), the plan it runs on, its reasoning, its options, its place in the
/// favorites. Turning something here picks the model too.
#[component]
fn ModelCard(
    agent: AgentKind,
    model: Option<String>,
    chat_agent: AgentKind,
    chat_model: Option<String>,
    chat_family: Option<String>,
    effort: Option<String>,
    /// The chat picked its effort (not the agent's default).
    chosen_effort: bool,
    fast: bool,
    ultracode: bool,
    context: Option<String>,
    account: Option<String>,
    onpick: EventHandler<(AgentKind, Option<String>)>,
    onchoose: EventHandler<(AgentKind, Option<String>)>,
    oneffort: EventHandler<(Option<String>, bool)>,
    oncontext: EventHandler<String>,
    onaccount: EventHandler<String>,
    onultracode: EventHandler<bool>,
) -> Element {
    use crate::agent_models as am;
    let app = use_app();
    let account_here = if agent == chat_agent { account.clone() } else { None };
    // The Default row: what it runs now.
    let resolved = am::resolve_for(&app, &agent, account_here.as_deref(), None, None);
    let id = model.clone().or_else(|| resolved.family.clone().or(resolved.model.clone()));
    let choice = id.as_ref().and_then(|m| am::choices(&app, &agent).into_iter().find(|c| &c.id == m));
    let using = agent == chat_agent
        && match (&model, &chat_model) {
            (None, None) => true,
            (Some(m), Some(c)) => m == c || chat_family.as_deref() == Some(m.as_str()),
            _ => false,
        };
    let row = pick_rows(&app, &agent, account_here.as_deref(), true).into_iter().find(|r| r.id == model);
    let title = match (&model, &row) {
        (None, _) => "Default".to_string(),
        (Some(_), Some(r)) => r.label.clone(),
        (Some(m), None) => m.clone(),
    };
    // Default says what it runs, beside its name.
    let note = if model.is_none() { row.as_ref().map(|r| r.note.clone()).unwrap_or_default() } else { String::new() };
    let logo = id.as_deref().and_then(model_logo).or_else(|| agent_logo(&agent));
    let efforts: Vec<String> = choice.as_ref().map(|c| c.efforts.clone()).unwrap_or_default().into_iter().filter(|e| e != "ultracode").collect();
    // The effort it runs at when picked: the chat's own pick when this model
    // has it (picking keeps it), else what Lary resolves for it (the agent's
    // default goes with its default model), else the model's.
    let resolved_here = am::resolve_for(&app, &agent, account_here.as_deref(), model.as_deref(), None);
    let default_effort = resolved_here.effort.filter(|e| efforts.contains(e)).or_else(|| choice.as_ref().and_then(|c| c.default_effort.clone()));
    let carried = effort.clone().filter(|e| chosen_effort && efforts.contains(e));
    let sel_effort = if using { effort.clone().or(default_effort.clone()) } else { carried.or(default_effort.clone()) };
    let sel_fast = using && fast;
    let has_fast = choice.as_ref().is_some_and(|c| c.fast);
    let has_ultra = agent == AgentKind::ClaudeCode && choice.as_ref().is_some_and(|c| c.ultracode);
    let sel_ultra = using && ultracode;
    // Its context: as the agent says, else as Lary's registry knows it.
    let ctx_tokens = choice.as_ref().and_then(|c| c.context).or_else(|| id.as_deref().and_then(lary_core::models::lookup).and_then(|i| i.context));
    let params = choice.as_ref().and_then(|c| c.params.clone()).filter(|p| p.contexts.len() > 1);
    let sel_context = params.as_ref().and_then(|p| if using { context.clone().or(p.default_context.clone()) } else { p.default_context.clone() });
    // The plan's windows, as much as is left of each.
    let quota_account = account_here.clone().or_else(|| app.config.peek().default_account(&agent).map(|a| a.id.clone()));
    let windows: Vec<crate::quota::Window> = super::usage::QUOTAS
        .read()
        .as_ref()
        .and_then(|st| st.list.iter().find(|q| q.agent == agent && q.account_id == quota_account).or_else(|| st.list.iter().find(|q| q.agent == agent && q.account_id.is_none())).cloned())
        .map(|q| q.windows.into_iter().filter(|w| w.detail.is_none()).take(3).collect())
        .unwrap_or_default();
    let accounts: Vec<lary_core::Account> = if agent == chat_agent && agent != AgentKind::Chat { app.config.read().accounts_for(&agent).into_iter().cloned().collect() } else { Vec::new() };
    let runs_as = account.clone().or_else(|| app.config.peek().default_account(&agent).map(|a| a.id.clone()));
    // The account list, open or not, and what's typed in its search; shut
    // when the card moves to another model.
    let mut acct_open = use_signal(|| false);
    let mut acct_q = use_signal(String::new);
    {
        let key = (agent.clone(), model.clone());
        use_effect(use_reactive!(|key| {
            let _ = key;
            acct_open.set(false);
        }));
    }
    let acct_label = accounts.iter().find(|a| runs_as.as_deref() == Some(a.id.as_str())).map(|a| a.label.clone()).unwrap_or_else(|| "Default".into());
    let acct_rows: Vec<(lary_core::Account, bool, Option<String>)> = {
        let q = acct_q.read().trim().to_lowercase();
        accounts
            .iter()
            .map(|a| {
                let (ok, email) = crate::state::signed_in_as(a);
                (a.clone(), ok, email)
            })
            .filter(|(a, _, email)| q.is_empty() || a.label.to_lowercase().contains(&q) || email.as_deref().is_some_and(|e| e.to_lowercase().contains(&q)))
            .collect()
    };
    // Its place among the favorites (1 first), when it's one.
    let fav_at = model.as_ref().and_then(|m| app.config.read().settings.favorite_models.iter().position(|f| f.agent == agent && &f.model == m)).map(|i| i + 1);
    // Turning something on a model not in use picks it first.
    let pick_first = {
        let (k, m) = (agent.clone(), model.clone());
        move || {
            if !using {
                onchoose.call((k.clone(), m.clone()));
            }
        }
    };
    let set_effort = {
        let pf = pick_first.clone();
        move |e: String| {
            pf();
            oneffort.call((Some(e), sel_fast));
        }
    };
    let toggle_fast = {
        let (pf, se) = (pick_first.clone(), sel_effort.clone());
        move |_| {
            pf();
            oneffort.call((se.clone(), !sel_fast));
        }
    };
    let toggle_ultra = {
        let pf = pick_first.clone();
        move |_| {
            pf();
            onultracode.call(!sel_ultra);
        }
    };
    let pick_context = {
        let (k, m) = (agent.clone(), model.clone());
        move |c: String| {
            if !using {
                onpick.call((k.clone(), m.clone()));
            }
            oncontext.call(c);
        }
    };
    let star = {
        let (k, m) = (agent.clone(), model.clone());
        move |_| {
            if let Some(m) = m.clone() {
                let k = k.clone();
                app.update_config(move |c| c.settings.toggle_favorite(&k, &m));
            }
        }
    };
    let has_facts = ctx_tokens.is_some() || !windows.is_empty() || accounts.len() > 1;
    let has_settings = !efforts.is_empty() || has_fast || has_ultra || params.is_some();
    rsx! {
        div { class: "mp-card",
            onclick: move |e| {
                e.stop_propagation();
                if *acct_open.peek() {
                    acct_open.set(false);
                }
            },
            // Lary's grain in the corner (the picker's script draws it).
            div { class: "mc-dither" }
            div { class: "mc-head",
                span { class: "lg", if let Some(svg) = logo { Logo { svg, size: 18 } } else { Icon { i: I::Sparkle, size: 17, stroke: 1.5 } } }
                span { class: "nm", "{title}" }
                if !note.is_empty() { span { class: "note", "{note}" } }
            }
            if has_facts {
                div { class: "mc-facts",
                    if params.is_none() {
                        if let Some(t) = ctx_tokens {
                            div { class: "mc-fact", span { class: "k", "Context" } span { class: "v", "{lary_core::models::tokens_short(t)}" } }
                        }
                    }
                    for w in windows {
                        {
                            let left = (100.0 - w.used_pct).clamp(0.0, 100.0);
                            let on = (left / 10.0).round() as usize;
                            let name = match w.name.as_str() {
                                "5-hour" => "Session".to_string(),
                                "Weekly" => "Week".to_string(),
                                n => n.strip_prefix("Weekly · ").map(|m| format!("{m} week")).unwrap_or_else(|| n.to_string()),
                            };
                            let low = if left < 15.0 { " low" } else { "" };
                            rsx! {
                                div { key: "{w.name}", class: "mc-fact",
                                    span { class: "k", "{name} left" }
                                    span { class: "mc-cells{low}", for i in 0..10usize { span { key: "{i}", class: if i < on { "c on" } else { "c" } } } }
                                    span { class: "v pct", "{left:.0}%" }
                                }
                            }
                        }
                    }
                    // The account the chat runs as (the windows above are its
                    // plan's): its name, opening a small list to pick another
                    // (searchable: name or email).
                    if accounts.len() > 1 {
                        div { class: "mc-fact mc-accts",
                            span { class: "k", "Account" }
                            div { class: "mc-acct",
                                button { class: if acct_open() { "mc-acct-btn open" } else { "mc-acct-btn" },
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        acct_q.set(String::new());
                                        acct_open.toggle();
                                        if *acct_open.peek() {
                                            document::eval(ACCT_JS);
                                        }
                                    },
                                    span { "{acct_label}" }
                                    Icon { i: I::ChevronDown, size: 11 }
                                }
                                if acct_open() {
                                    div { class: "mc-acct-pop", onclick: move |e| e.stop_propagation(),
                                        onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { e.stop_propagation(); acct_open.set(false); },
                                        input { class: "mc-acct-q", placeholder: "Search accounts", value: "{acct_q}", autofocus: true, spellcheck: "false",
                                            oninput: move |e| acct_q.set(e.value()),
                                        }
                                        div { class: "mc-acct-list",
                                            for (a, ok, email) in acct_rows.clone() {
                                                {
                                                    let on = runs_as.as_deref() == Some(a.id.as_str());
                                                    let aid = a.id.clone();
                                                    let tip = if ok { String::new() } else { "Not signed in".to_string() };
                                                    rsx! {
                                                        button { key: "{a.id}", class: if ok { "mc-acct-row" } else { "mc-acct-row off" }, title: "{tip}",
                                                            onclick: move |_| { acct_open.set(false); onaccount.call(aid.clone()); },
                                                            span { class: "nm", "{a.label}" }
                                                            span { class: "em", "{email.clone().unwrap_or_default()}" }
                                                            span { class: "check", style: if on { "visibility: visible;" } else { "visibility: hidden;" }, Icon { i: I::Check, size: 12 } }
                                                        }
                                                    }
                                                }
                                            }
                                            if acct_rows.is_empty() { div { class: "mc-acct-empty", "No accounts match." } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if has_settings {
                div { class: "mc-settings",
                    if !efforts.is_empty() {
                        div { class: "mc-label",
                            span { "Reasoning" }
                            span { class: "v", {sel_effort.as_deref().map(lary_agents::models::effort_label).unwrap_or_default()} }
                        }
                        EffortSlider { efforts: efforts.clone(), selected: sel_effort.clone(), onpick: set_effort }
                    }
                    if let Some(p) = params.clone() {
                        div { class: "mc-label", span { "Context" } }
                        div { class: "mc-seg",
                            for (v, label) in p.contexts.clone() {
                                {
                                    let on = sel_context.as_deref() == Some(v.as_str());
                                    let pc = pick_context.clone();
                                    rsx! { button { key: "{v}", class: if on { "on" } else { "" }, onclick: move |_| pc(v.clone()), "{label}" } }
                                }
                            }
                        }
                    }
                    if has_fast {
                        button { class: "mc-opt", title: "Faster responses, at a higher price", onclick: toggle_fast,
                            Icon { i: I::Gauge, size: 14, stroke: 1.5 }
                            span { "Fast mode" }
                            span { class: if sel_fast { "toggle on sm" } else { "toggle sm" } }
                        }
                    }
                    if has_ultra {
                        button { class: "mc-opt", title: "Claude Code runs big tasks as workflows of many agents in the background, at the effort picked. Uses much more of your plan.", onclick: toggle_ultra,
                            Icon { i: I::Workflow, size: 14, stroke: 1.5 }
                            span { "Ultracode" }
                            span { class: if sel_ultra { "toggle on sm" } else { "toggle sm" } }
                        }
                    }
                }
            }
            if model.is_some() {
                // A favorite says its place among them; pressing it again takes
                // it out.
                div { class: "mc-foot",
                    button { class: if fav_at.is_some() { "mc-fav on" } else { "mc-fav" }, onclick: star,
                        title: if fav_at.is_some() { "In your favorites (press to take it out)" } else { "Keep it at the top of the list" },
                        "Favorite"
                        if let Some(n) = fav_at { span { class: "n", "{n}" } }
                    }
                }
            }
        }
    }
}

/// Reasoning, as a slider: a stop for each level, the bar filled up to the
/// one picked (it moves there on a spring, and a pick stirs the dots along
/// the knob's way); a click or a drag across it picks.
#[component]
fn EffortSlider(efforts: Vec<String>, selected: Option<String>, onpick: EventHandler<String>) -> Element {
    let n = efforts.len().max(1);
    let idx = selected.as_ref().and_then(|s| efforts.iter().position(|e| e == s)).unwrap_or(0);
    // Where a level sits along the bar, 0 to 1 (the knob's place for it).
    let at = move |i: usize| if n > 1 { i as f64 / (n - 1) as f64 } else { 1.0 };
    rsx! {
        div { class: "mc-slider", role: "slider", "aria-valuenow": "{idx}", "aria-valuemax": "{n - 1}", style: "--p: {at(idx):.4};",
            // Under the fill: it covers and uncovers them as it moves.
            div { class: "ticks",
                for i in 0..n {
                    span { key: "{i}", class: "tick", style: "--t: {at(i):.4};" }
                }
            }
            // Its dots: drawn by the grain script, on a grid that moves
            // with the knob.
            div { class: "fill", canvas { class: "mc-dots" } }
            div { class: "knob" }
            div { class: "stops",
                for (i, e) in efforts.iter().cloned().enumerate() {
                    {
                        let e2 = e.clone();
                        let e3 = e.clone();
                        let tip = match lary_agents::models::effort_note(&e) {
                            Some(n) => format!("{} · {n}", lary_agents::models::effort_label(&e)),
                            None => lary_agents::models::effort_label(&e).to_string(),
                        };
                        let pick = move |e: String| onpick.call(e);
                        rsx! {
                            button { key: "{e}", class: if i == idx { "stop on" } else { "stop" }, title: "{tip}",
                                onmousedown: move |_| pick(e2.clone()),
                                onmouseenter: move |ev: MouseEvent| {
                                    if ev.held_buttons().contains(dioxus::html::input_data::MouseButton::Primary) {
                                        pick(e3.clone());
                                    }
                                },
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One model in the picker: its logo, its name and what sets it apart.
/// Pointing at it shows it in the card beside the list.
#[component]
fn PickRowItem(agent: AgentKind, row: PickRow, checked: bool, onpick: EventHandler<()>, onhover: EventHandler<()>) -> Element {
    let mlogo = row.logo_id.as_deref().and_then(model_logo).or_else(|| agent_logo(&agent));
    rsx! {
        button { class: if checked { "menu-item mp-row checked" } else { "menu-item mp-row" },
            onclick: move |_| onpick.call(()),
            onmouseenter: move |_| onhover.call(()),
            onfocus: move |_| onhover.call(()),
            span { class: "lg", if let Some(svg) = mlogo { Logo { svg, size: 16 } } else { Icon { i: I::Sparkle, size: 15, stroke: 1.5 } } }
            span { class: "mp-name",
                span { class: "mp-label", "{row.label}" }
                if !row.note.is_empty() { span { class: "mp-note", "{row.note}" } }
            }
            span { class: "check", style: if checked { "visibility: visible;" } else { "visibility: hidden;" }, Icon { i: I::Check, size: 13 } }
        }
    }
}

/// Lary changed the composer's text itself (see `put_gen`).
fn bump(mut g: Signal<u64>) {
    g += 1;
}

/// The "+" menu: what can go with the message (files and images, a file of
/// the project, another session, a subagent, the diff), then the agent's
/// commands and skills, then what can be done (plan mode, fork, MCP
/// servers). A row that opens a page of the @ / / menu shows its path.
#[component]
fn PlusMenu(open: Signal<bool>, items: Vec<Vec<Sugg>>, onpick: EventHandler<Sugg>) -> Element {
    let mut open = open;
    rsx! {
        div { class: "menu-anchor",
            button { class: if open() { "plus-btn open" } else { "plus-btn" }, title: "Add files, context or commands", onclick: move |_| open.set(true),
                Icon { i: I::Plus, size: 16, stroke: 1.6 }
            }
            Dropdown { open, up: true, class: "plus-menu",
                for (gi, group) in items.into_iter().enumerate() {
                    if gi > 0 { div { key: "sep{gi}", class: "menu-sep" } }
                    for sg in group {
                        {
                            let label = sg.label.clone();
                            let (icon, cmd, on) = (sg.icon, sg.cmd.clone(), sg.on);
                            rsx! {
                                MenuItem { key: "{gi}-{label}", label: label.clone(), icon: Some(icon), checked: on,
                                    sub: (!cmd.is_empty()).then_some(cmd),
                                    onclick: move |_| { open.set(false); onpick.call(sg.clone()); },
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The chat's settings (the sliders beside +): its mode and permissions,
/// each a submenu, the agent's MCP servers and skills, and for a chat that
/// has started, Pin, Fork, its own CLI and Export as.
#[component]
fn ConfigMenu(session_id: Option<String>, agent: AgentKind, groups: Vec<ModeGroupView>, onpick: EventHandler<(usize, Option<String>)>) -> Element {
    let mut app = use_app();
    let mut open = use_signal(|| false);
    let pinned = session_id.as_ref().is_some_and(|id| app.sessions.read().iter().any(|s| &s.id == id && s.pinned));
    let tip = groups.iter().map(|g| g.options.get(g.chosen).map(|o| o.label).unwrap_or("")).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" · ");
    let mut customize = move |kind: lary_agents::harness::ItemKind, k: AgentKind| {
        app.ui.write().customize_focus = Some((Some(kind), Some(k)));
        app.navigate(crate::state::View::Customize);
    };
    rsx! {
        div { class: "menu-anchor",
            button { class: if open() { "plus-btn cfg-btn open" } else { "plus-btn cfg-btn" }, title: if tip.is_empty() { "Chat settings".to_string() } else { format!("Chat settings · {tip}") },
                onclick: move |_| open.set(true),
                Icon { i: I::Settings2, size: 16, stroke: 1.6 }
            }
            Dropdown { open, up: true, class: "cfg-menu".to_string(),
                for (gi, g) in groups.iter().cloned().enumerate() {
                    {
                        let chosen = g.options.get(g.chosen).cloned();
                        let icon = if gi == 0 { chosen.as_ref().map(|o| mode_icon(o.id)).unwrap_or(I::Infinity) } else { I::Lock };
                        rsx! {
                            super::SubMenu { key: "g{gi}", label: g.label.to_string(), icon, value: chosen.map(|o| o.label.to_string()),
                                for (oi, o) in g.options.iter().cloned().enumerate() {
                                    {
                                        let v = pick_value(&g, oi);
                                        let on = oi == g.chosen;
                                        let tip = if oi == g.default && !o.description.is_empty() { format!("{} (default)", o.description) } else { o.description.to_string() };
                                        rsx! {
                                            button { key: "{o.id}", class: if on { "menu-item checked" } else { "menu-item" }, title: "{tip}",
                                                onclick: move |_| { open.set(false); onpick.call((gi, v.clone())); },
                                                span { class: "muted", Icon { i: if gi == 0 { mode_icon(o.id) } else { permission_icon(o.id) }, size: 14 } }
                                                span { class: "ellipsis", "{o.label}" }
                                                if on { span { class: "check", Icon { i: I::Check, size: 13 } } }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !groups.is_empty() {
                    div { class: "menu-sep" }
                }
                MenuItem { label: "MCP servers".to_string(), icon: Some(I::Server), title: Some(format!("{}'s MCP servers, in Customize", agent.display_name())),
                    onclick: { let k = agent.clone(); move |_| { open.set(false); customize(lary_agents::harness::ItemKind::Mcp, k.clone()); } } }
                MenuItem { label: "Skills".to_string(), icon: Some(I::Wand), title: Some(format!("{}'s skills, in Customize", agent.display_name())),
                    onclick: { let k = agent.clone(); move |_| { open.set(false); customize(lary_agents::harness::ItemKind::Skill, k.clone()); } } }
                if let Some(id) = session_id.clone() {
                    div { class: "menu-sep" }
                    {
                        let (a, b, c, d) = (id.clone(), id.clone(), id.clone(), id.clone());
                        rsx! {
                            MenuItem { label: if pinned { "Unpin".to_string() } else { "Pin".to_string() }, icon: Some(if pinned { I::PinOff } else { I::Pin }), onclick: move |_| { open.set(false); app.toggle_pin(&a); } }
                            MenuItem { label: "Fork".to_string(), icon: Some(I::Fork), onclick: move |_| { open.set(false); app.fork(&b, None); } }
                            MenuItem { label: "Open in the agent's CLI".to_string(), icon: Some(I::Terminal), onclick: move |_| { open.set(false); app.open_in_terminal(&c); } }
                            super::SubMenu { label: "Export as", icon: I::Upload,
                                for f in lary_formats::ExportFormat::ALL.iter().copied() {
                                    MenuItem { key: "{f.label()}", label: f.label().to_string(),
                                        onclick: { let d = d.clone(); move |_| { open.set(false); app.export(&d, f); } } }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// An icon for a permissions option (Codex's sandbox and approvals).
fn permission_icon(id: &str) -> I {
    let id = id.to_ascii_lowercase();
    if id.contains("read") {
        I::Eye
    } else if id.contains("full") || id.contains("bypass") || id.contains("yolo") {
        I::Zap
    } else if id.contains("review") {
        I::Check
    } else {
        I::Lock
    }
}

/// An icon for an agent's mode, from what it lets the agent do.
fn mode_icon(id: &str) -> I {
    let id = id.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| id.contains(w));
    if has(&["plan", "spec", "architect"]) {
        I::List
    } else if has(&["read", "ask"]) {
        I::Eye
    } else if has(&["bypass", "skip", "full", "yolo", "everything", "rush", "allow-all"]) {
        I::Zap
    } else if has(&["edit"]) {
        I::Pencil
    } else if has(&["code", "build", "agent"]) {
        I::Code
    } else if has(&["auto", "smart"]) {
        I::Infinity
    } else if has(&["low", "medium", "high"]) {
        I::Gauge
    } else {
        // Default, normal, manual: it asks first.
        I::Lock
    }
}

/// A project's other worktrees (the Existing worktree submenu): a search,
/// then those a chat runs in, by the chat's name, and the rest, by their
/// folder; each with its branch (or "detached") and commit.
#[component]
fn WorktreeList(trees: Option<Vec<lary_agents::git::Worktree>>, query: Signal<String>, existing: Option<String>, onpick: EventHandler<String>) -> Element {
    let app = use_app();
    let mut query = query;
    let q = query.read().trim().to_lowercase();
    let sessions = app.sessions.read();
    // The chat running in a worktree: it says so (or made it: its branch
    // is `lary/agent-<the chat's id's end>`).
    let user_of = |t: &lary_agents::git::Worktree| {
        let same = |a: &str, b: &str| a.replace('\\', "/").trim_end_matches('/').eq_ignore_ascii_case(b.replace('\\', "/").trim_end_matches('/'));
        sessions
            .iter()
            .find(|s| s.worktree_path.as_deref().is_some_and(|p| same(p, &t.path)))
            .or_else(|| t.branch.as_deref().and_then(|b| b.strip_prefix("lary/agent-").or_else(|| b.strip_prefix("larrier/agent-"))).and_then(|end| sessions.iter().find(|s| s.id.ends_with(end))))
            .map(|s| s.title.clone())
    };
    let rows: Vec<(lary_agents::git::Worktree, Option<String>)> = trees.clone().unwrap_or_default().into_iter().map(|t| { let u = user_of(&t); (t, u) }).collect();
    let folder = |t: &lary_agents::git::Worktree| std::path::Path::new(&t.path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| t.path.clone());
    let shown: Vec<(lary_agents::git::Worktree, Option<String>)> = rows
        .into_iter()
        .filter(|(t, u)| q.is_empty() || [u.clone().unwrap_or_default(), folder(t), t.name()].iter().any(|s| s.to_lowercase().contains(&q)))
        .collect();
    let in_use: Vec<_> = shown.iter().filter(|(_, u)| u.is_some()).cloned().collect();
    let free: Vec<_> = shown.iter().filter(|(_, u)| u.is_none()).cloned().collect();
    let row = move |t: lary_agents::git::Worktree, user: Option<String>| {
        let title = user.unwrap_or_else(|| folder(&t));
        let at = format!("{} @ {}", t.branch.clone().unwrap_or_else(|| "detached".into()), t.head.clone().unwrap_or_default());
        let on = existing.as_deref() == Some(t.path.as_str());
        let p = t.path.clone();
        rsx! {
            button { key: "{t.path}", class: if on { "menu-item wt-row checked menu-fresh" } else { "menu-item wt-row menu-fresh" }, title: "{t.path}",
                onclick: move |_| onpick.call(p.clone()),
                span { class: "muted", Icon { i: I::GitBranch, size: 14 } }
                span { class: "wt-text",
                    span { class: "ellipsis wt-title", "{title}" }
                    span { class: "ellipsis wt-sub", "{at}" }
                }
                if on { span { class: "check", Icon { i: I::Check, size: 13 } } }
            }
        }
    };
    rsx! {
        div { class: "menu-search",
            Icon { i: I::Search, size: 13 }
            input { placeholder: "Search worktrees", value: "{query}", spellcheck: "false", oninput: move |e| query.set(e.value()) }
        }
        match trees {
            None => rsx! { super::MenuSkeleton { rows: 3, two_line: true } },
            Some(all) if all.is_empty() => rsx! { div { class: "menu-empty", "No other worktrees" } },
            Some(_) => rsx! {
                if shown.is_empty() {
                    div { class: "menu-empty", "No worktrees match" }
                }
                if !in_use.is_empty() {
                    div { class: "menu-label", "In use" }
                    for (t, u) in in_use { {row(t, u)} }
                }
                if !free.is_empty() {
                    div { class: "menu-label", "Not in use" }
                    for (t, u) in free { {row(t, u)} }
                }
            },
        }
    }
}

/// The branch a new chat starts on (far right above the composer): the
/// project's branches, its default marked; picked for a new worktree it's
/// the branch the worktree starts from, for the checkout itself it's
/// switched to. A chat running in a worktree that's already there keeps
/// that worktree's branch.
#[component]
fn BranchPicker(folder: Option<String>, current: Option<String>, new_tree: bool, existing: Option<String>) -> Element {
    let mut app = use_app();
    let mut open = use_signal(|| false);
    // The project's branches and its default: known at once from the last
    // read, read again quietly when the project changes and on opening.
    // `None` only before the first read finishes.
    let mut list = use_signal(|| None::<(Vec<String>, String)>);
    use_effect(use_reactive!(|folder| {
        let Some(f) = folder else {
            list.set(None);
            return;
        };
        list.set(branches_known(&f));
        spawn(refresh_branches(f, list));
    }));
    let mut q = use_signal(String::new);
    let base = app.draft.read().base_branch.clone();
    let shown_branch = if new_tree { base.clone().or(current.clone()) } else { current.clone() };
    let label = shown_branch.clone().unwrap_or_else(|| "Branch".into());
    let fixed = existing.is_some();
    let f2 = folder.clone();
    let query = q.read().trim().to_lowercase();
    let rows: Vec<String> = list.read().as_ref().map(|(b, _)| b.iter().filter(|n| query.is_empty() || n.to_lowercase().contains(&query)).cloned().collect()).unwrap_or_default();
    let default = list.read().as_ref().map(|(_, d)| d.clone());
    let many = list.read().as_ref().is_some_and(|(b, _)| b.len() > 8);
    rsx! {
        div { class: "menu-anchor branch-pick",
            button { class: "env-chip", disabled: fixed,
                title: if fixed { "The worktree's branch".to_string() } else if new_tree { "The branch the new worktree starts from".to_string() } else { "The branch checked out in the project".to_string() },
                onclick: move |_| {
                    let Some(f) = f2.clone() else { return };
                    q.set(String::new());
                    open.set(true);
                    spawn(refresh_branches(f, list));
                },
                Icon { i: I::GitBranch, size: 14, stroke: 1.5 }
                span { class: "ellipsis", "{label}" }
                if !fixed { Icon { i: I::ChevronDown, size: 12 } }
            }
            Dropdown { open, up: false, right: true, class: "branch-menu".to_string(),
                if many {
                    div { class: "menu-search",
                        Icon { i: I::Search, size: 13 }
                        input { placeholder: "Search branches", value: "{q}", autofocus: true, spellcheck: "false", oninput: move |e| q.set(e.value()) }
                    }
                }
                {
                    let pick = move |b: String| {
                        open.set(false);
                        if new_tree {
                            app.draft.write().base_branch = Some(b);
                        } else if let Some(f) = folder.clone() {
                            spawn(async move {
                                let b2 = b.clone();
                                let r = tokio::task::spawn_blocking(move || lary_agents::git::switch(std::path::Path::new(&f), &b2)).await;
                                match r {
                                    Ok(Ok(())) => app.toast(format!("Switched to {b}")),
                                    Ok(Err(e)) => app.toast_err(format!("Couldn't switch to {b}: {e}")),
                                    Err(_) => {}
                                }
                            });
                        }
                    };
                    let sb = shown_branch.clone();
                    let item = move |b: String| {
                        let on = sb.as_deref() == Some(b.as_str());
                        let is_default = default.as_deref() == Some(b.as_str());
                        let b2 = b.clone();
                        let mut pick = pick.clone();
                        rsx! {
                            button { key: "{b}", class: if on { "menu-item checked" } else { "menu-item" }, title: "{b}",
                                onclick: move |_| pick(b2.clone()),
                                span { class: "muted", Icon { i: I::GitBranch, size: 14 } }
                                span { class: "ellipsis", "{b}" }
                                if is_default { span { class: "sub", "Default" } }
                                if on { span { class: "check", Icon { i: I::Check, size: 13 } } }
                            }
                        }
                    };
                    match list.read().clone() {
                        // Before the very first read: the branch in use; the
                        // rest join it when they're read, with no loader.
                        None => rsx! {
                            if let Some(b) = shown_branch.clone() { {item(b)} }
                        },
                        Some(_) => rsx! {
                            for b in rows.clone() { {item(b)} }
                            if rows.is_empty() { div { class: "menu-empty", "No branches match" } }
                        },
                    }
                }
            }
        }
    }
}

/// Each project's branches (the default first, then the most recent) and
/// its default branch, as last read.
static BRANCHES: OnceLock<Mutex<std::collections::HashMap<String, (Vec<String>, String)>>> = OnceLock::new();

fn branches_known(folder: &str) -> Option<(Vec<String>, String)> {
    BRANCHES.get_or_init(Default::default).lock().ok()?.get(folder).cloned()
}

/// Read a project's branches again; the menu changes only if they did.
async fn refresh_branches(folder: String, mut list: Signal<Option<(Vec<String>, String)>>) {
    let f = folder.clone();
    let got = tokio::task::spawn_blocking(move || {
        let p = std::path::Path::new(&f);
        (lary_agents::git::branches(p), lary_agents::git::default_branch(p))
    })
    .await
    .ok();
    let Some((mut names, default)) = got else { return };
    if let Some(i) = names.iter().position(|b| *b == default) {
        let d = names.remove(i);
        names.insert(0, d);
    }
    let now = Some((names, default));
    if let Ok(mut m) = BRANCHES.get_or_init(Default::default).lock() {
        m.insert(folder, now.clone().unwrap_or_default());
    }
    if *list.peek() != now {
        list.set(now);
    }
}

/// This computer's name, as the system shows it ("MAIN").
fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Where a chat runs ("This PC ▾"): the machine (this PC; a cloud of your
/// own is coming), then, in a git project, how: in a new worktree, in one
/// that's already there, or in the checkout itself. One line a row. A chat
/// that has started shows where it runs; it can't move.
#[component]
fn EnvPicker(
    open: Signal<bool>,
    worktree: bool,
    is_repo: bool,
    session: bool,
    label: String,
    #[props(default)] folder: Option<String>,
    #[props(default)] existing: Option<String>,
) -> Element {
    let mut app = use_app();
    let mut open = open;
    // The project's worktrees: read in the background when the menu opens
    // (`None` while that runs), and at first when the chat runs in one, to
    // name it by its branch.
    let mut trees = use_signal(|| match (&existing, &folder) {
        (Some(_), Some(f)) => Some(lary_agents::git::worktrees(std::path::Path::new(f))),
        _ => Some(Vec::new()),
    });
    let mut tree_q = use_signal(String::new);
    let host = host_name();
    let f2 = folder.clone();
    let in_tree = worktree && is_repo;
    let existing_name = existing.as_ref().map(|p| {
        trees
            .read()
            .iter()
            .flatten()
            .find(|t| &t.path == p)
            .map(|t| t.name())
            .unwrap_or_else(|| std::path::Path::new(p).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default())
    });
    let set = move |wt: bool, path: Option<String>| {
        let mut d = app.draft.write();
        d.worktree = wt;
        d.existing_worktree = path;
    };
    rsx! {
        div { class: "menu-anchor",
            button { class: "env-chip",
                onclick: move |_| {
                    if !session && is_repo {
                        if let Some(f) = f2.clone() {
                            trees.set(None);
                            tree_q.set(String::new());
                            spawn(async move {
                                let list = tokio::task::spawn_blocking(move || lary_agents::git::worktrees(std::path::Path::new(&f))).await.unwrap_or_default();
                                trees.set(Some(list));
                            });
                        }
                    }
                    open.set(true);
                },
                Icon { i: if in_tree { I::Layers } else { I::Laptop }, size: 14, stroke: 1.5 }
                span { {existing_name.clone().filter(|_| in_tree).unwrap_or(label)} }
                Icon { i: I::ChevronDown, size: 12 }
            }
            Dropdown { open, up: session, class: "env-menu".to_string(),
                div { class: "menu-label", "Run on" }
                div { class: "menu-item env-soon", title: "Coming soon",
                    span { class: "muted", Icon { i: I::Cloud, size: 14 } }
                    span { "Cloud" }
                    span { class: "env-faint ellipsis", "Run your own Cloud" }
                    span { class: "soon", "Coming soon" }
                }
                button { class: "menu-item checked", title: folder.clone().unwrap_or_default(), onclick: move |_| open.set(false),
                    span { class: "muted", Icon { i: I::Laptop, size: 14 } }
                    if let Some(h) = &host {
                        span { "{h}" }
                        span { class: "env-faint", "This PC" }
                    } else {
                        span { "This PC" }
                    }
                    if let Some(f) = &folder {
                        span { class: "env-faint env-path ellipsis", "{short_path(f)}" }
                    }
                    span { class: "check", Icon { i: I::Check, size: 13 } }
                }
                if is_repo {
                    div { class: "menu-sep" }
                    MenuItem { label: "New worktree".to_string(), icon: Some(I::Layers), checked: in_tree && existing.is_none(), disabled: session,
                        title: Some("A git checkout of its own, on a new branch".to_string()),
                        onclick: { let mut set = set; move |_| { open.set(false); set(true, None); } } }
                    super::SubMenu { label: "Existing worktree", icon: I::GitBranch, value: existing_name.clone(), checked: in_tree && existing.is_some(),
                        disabled: session,
                        WorktreeList { trees: trees.read().clone(), query: tree_q, existing: existing.clone(),
                            onpick: move |p: String| { open.set(false); let mut set = set; set(true, Some(p)); } }
                    }
                    MenuItem { label: "Current checkout".to_string(), icon: Some(I::Folder), checked: !in_tree, disabled: session,
                        title: Some("The project folder itself".to_string()),
                        onclick: { let mut set = set; move |_| { open.set(false); set(false, None); } } }
                }
                if session {
                    div { class: "env-note", Icon { i: I::Info, size: 12 } "A chat keeps the place it started in" }
                }
            }
        }
    }
}

static HARNESS: OnceLock<Mutex<Option<Vec<HarnessItem>>>> = OnceLock::new();

/// Agent skills and commands (discovered once in the background).
fn harness_items(app: &App) -> Vec<HarnessItem> {
    let cell = HARNESS.get_or_init(|| Mutex::new(None));
    if let Some(v) = cell.lock().ok().and_then(|g| g.clone()) {
        return v;
    }
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let ws: Vec<std::path::PathBuf> = app.config.read().workspaces.iter().map(|w| std::path::PathBuf::from(&w.path)).collect();
        std::thread::spawn(move || {
            let items = lary_agents::harness::discover(&ws);
            if let Some(c) = HARNESS.get() {
                if let Ok(mut g) = c.lock() {
                    *g = Some(items);
                }
            }
        });
    }
    Vec::new()
}

/// The byte offset of the caret, `after` characters before the end.
fn caret_at(text: &str, after: usize) -> usize {
    let n = text.chars().count();
    text.char_indices().nth(n.saturating_sub(after)).map(|(i, _)| i).unwrap_or(text.len())
}

/// The text without its objects' tokens.
fn strip_tokens(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in text.chars() {
        match c {
            super::mentions::OPEN => inside = true,
            super::mentions::CLOSE => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".next", "dist", "build", "__pycache__", ".venv", "venv", ".idea", ".turbo", ".cache", "vendor"];

/// Relative file paths under `root` (forward slashes), breadth-limited.
fn list_files(root: &str, max: usize) -> Vec<String> {
    let base = std::path::Path::new(root);
    let mut out = Vec::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let p = e.path();
            if p.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push(p);
                }
            } else if let Ok(rel) = p.strip_prefix(base) {
                out.push(rel.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"));
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}
