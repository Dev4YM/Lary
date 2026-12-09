//! Rendering of an LSF conversation: sticky prompt cards, quiet "Read /
//! Searched / Thought" steps grouped into "Explored …", command cards, edit
//! cards with inline diff previews, plans and live streaming state.
//!
//! Built for very long chats: only the newest turns are mounted (older ones
//! load as you scroll up), and each turn re-renders only when its own
//! content changes — a streaming reply never re-renders the history.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use dioxus::prelude::*;
use lary_core::{
    lsf::{short_path, MediaSource},
    FileDiff, Message, Part, PlanEntry, PlanStatus, Role, ToolCall, ToolKind, ToolStatus,
};

use crate::icons::{Icon, I};
use crate::markdown;
use crate::state::{use_app, RightTab};

/// Turns mounted at first; scrolling up loads this many more each time.
const TURN_WINDOW: usize = 24;
/// Most prompts shown as dashes in the turn navigator.
const NAV_MAX: usize = 48;
/// Steps of one turn mounted at first; huge turns reveal more on demand.
const STEP_WINDOW: usize = 80;
/// The cut before them moves this many steps at a time.
const STEP_BLOCK: usize = 20;
/// While the reader is inside a turn its steps stay, up to this many.
const STEP_HELD_MAX: usize = 600;

/// Where a turn sits in the message list.
#[derive(Clone, PartialEq)]
struct TurnSpan {
    key: String,
    start: usize,
    end: usize,
    user_id: Option<String>,
}

fn turn_spans(messages: &[Message]) -> Vec<TurnSpan> {
    let mut out: Vec<TurnSpan> = Vec::new();
    // Keys must be unique among siblings even if a source repeats an id.
    let mut seen = std::collections::HashSet::new();
    for (i, m) in messages.iter().enumerate() {
        if m.role == Role::User || out.is_empty() {
            let key = if seen.insert(m.id.clone()) { m.id.clone() } else { format!("{}~{i}", m.id) };
            out.push(TurnSpan { key, start: i, end: i + 1, user_id: (m.role == Role::User).then(|| m.id.clone()) });
        } else if let Some(t) = out.last_mut() {
            t.end = i + 1;
        }
    }
    out
}

/// Cheap content fingerprint of a turn: changes whenever anything it shows
/// changes (text grows, a tool finishes, feedback is given).
fn turn_fp(msgs: &[Message], feedback: Option<&str>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for m in msgs {
        m.id.hash(&mut h);
        m.parts.len().hash(&mut h);
        for p in &m.parts {
            match p {
                Part::Text { text } => (0u8, text.len()).hash(&mut h),
                Part::Reasoning { text, duration_ms } => (1u8, text.len(), duration_ms).hash(&mut h),
                Part::Tool(t) => {
                    2u8.hash(&mut h);
                    std::mem::discriminant(&t.status).hash(&mut h);
                    (t.output.as_ref().map(|o| o.len()), t.diffs.len(), t.is_error, t.subagent.len(), t.subagent.last().map(|m| m.parts.len()), t.title.as_ref().map(|x| x.len())).hash(&mut h);
                }
                Part::Plan { entries } => {
                    3u8.hash(&mut h);
                    for e in entries {
                        (e.content.len(), std::mem::discriminant(&e.status)).hash(&mut h);
                    }
                }
                Part::Error { message } => (4u8, message.len()).hash(&mut h),
                Part::Notice { text } => (5u8, text.len()).hash(&mut h),
                Part::File { path, .. } => (6u8, path.len()).hash(&mut h),
                Part::Image { .. } => 7u8.hash(&mut h),
            }
        }
    }
    feedback.hash(&mut h);
    h.finish()
}

/// One prompt in the timeline.
#[derive(Clone, PartialEq)]
struct NavItem {
    ti: usize,
    uid: String,
    prompt: String,
    answer: String,
    /// "3h ago · worked 4m".
    meta: String,
}

/// What the transcript mounts for one turn.
#[derive(Clone, PartialEq)]
struct TurnRow {
    key: String,
    start: usize,
    end: usize,
    fp: u64,
    started: chrono::DateTime<chrono::Utc>,
    ended: chrono::DateTime<chrono::Utc>,
}

/// Where chat `id` was left scrolled: `v` is `{turn, offset}`, or null at
/// the newest (the page sends it once scrolling settles).
pub fn keep_scroll(id: &str, v: &serde_json::Value) {
    match serde_json::from_value::<Scrolled>(v.clone()) {
        Ok(s) => crate::keep::set_value(id, "scroll", &Some(s)),
        Err(_) => crate::keep::set_value(id, "scroll", &None::<Scrolled>),
    }
}

/// Where a chat was scrolled to when left (kept unless it was at the
/// bottom): a turn, counted from the first, and how far its top was above
/// the view's.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Scrolled {
    turn: usize,
    offset: f64,
}

/// Where open cards are kept: the chat (or a subagent of it) on screen.
#[derive(Clone, PartialEq)]
pub struct CardKeep(pub String);

/// A card's open state, kept with the chat it's in (when it has an id), so
/// it opens again as the user left it.
pub fn use_card_open(id: Option<String>) -> Signal<bool> {
    let key = try_use_context::<CardKeep>().zip(id).map(|(c, id)| (c.0, id));
    let k0 = key.clone();
    let open = use_signal(move || k0.as_ref().is_some_and(|(chat, id)| crate::keep::value::<Vec<String>>(chat, "cards").unwrap_or_default().contains(id)));
    use_effect(move || {
        let on = open();
        let Some((chat, id)) = &key else { return };
        let mut v: Vec<String> = crate::keep::value(chat, "cards").unwrap_or_default();
        let had = v.contains(id);
        if on == had {
            return;
        }
        if on {
            v.push(id.clone());
            // The newest few hundred are enough.
            let extra = v.len().saturating_sub(400);
            v.drain(..extra);
        } else {
            v.retain(|x| x != id);
        }
        crate::keep::set_value(chat, "cards", &v);
    });
    open
}

#[component]
pub fn Transcript(id: String) -> Element {
    let _m = crate::perf::mark("draw: transcript");
    let app = use_app();
    use_context_provider(|| CardKeep(id.clone()));
    // Opened where it was left (in a past launch too), else at the bottom.
    let kept = use_hook(|| crate::keep::value::<Scrolled>(&id, "scroll"));
    let mut shown = use_signal(|| {
        let total = app.with_session(&id, |s| turn_spans(&s.messages).len()).unwrap_or(0);
        kept.map(|k| total.saturating_sub(k.turn)).unwrap_or(0).max(TURN_WINDOW)
    });
    // Messages sent into the turn that are being taken back.
    let taking_back = crate::state::use_ui(|u| u.unsteering.clone())();
    let Some(sig) = app.session_sig(&id) else { return rsx! {} };
    let tid = format!("transcript-{}", &id[id.len().saturating_sub(10)..]);

    // Everything the view needs, computed without cloning the conversation.
    let (rows, nav, total, empty, waiting, updated) = {
        let s = sig.read();
        let spans = turn_spans(&s.messages);
        let total = spans.len();
        let first = total.saturating_sub(shown());
        let rows: Vec<TurnRow> = spans[first..]
            .iter()
            .enumerate()
            .map(|(i, sp)| {
                let msgs = &s.messages[sp.start..sp.end];
                let last_reply = msgs.iter().rev().find(|m| m.role != Role::User && m.role != Role::System);
                let fb = last_reply.and_then(|m| s.extra.get(&format!("feedback:{}", m.id))).and_then(|v| v.as_str());
                let next = spans.get(first + i + 1).map(|n| s.messages[n.start].created_at);
                // A reply that rested on background work ended when it did,
                // not when the next prompt came.
                let rested = last_reply
                    .and_then(|m| s.extra.get(&format!("ended:{}", m.id)))
                    .and_then(|v| v.as_str())
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.with_timezone(&chrono::Utc));
                let ended = next.unwrap_or(s.updated_at);
                TurnRow {
                    key: sp.key.clone(),
                    start: sp.start,
                    end: sp.end,
                    fp: turn_fp(msgs, fb),
                    started: msgs[0].created_at,
                    ended: rested.map(|r| r.min(ended)).unwrap_or(ended),
                }
            })
            .collect();
        // The prompt timeline: each prompt with a preview of its answer.
        let with_prompt: Vec<(usize, &TurnSpan)> = spans.iter().enumerate().filter(|(_, t)| t.user_id.is_some()).collect();
        let nav: Vec<NavItem> = with_prompt[with_prompt.len().saturating_sub(NAV_MAX)..]
            .iter()
            .map(|(i, t)| {
                let msgs = &s.messages[t.start..t.end];
                let (q, _) = super::mentions::split_mentions(&msgs[0].text());
                let answer = msgs
                    .iter()
                    .rev()
                    .filter(|m| m.role == Role::Assistant)
                    .find_map(|m| m.parts.iter().rev().find_map(|p| match p { Part::Text { text } if !text.trim().is_empty() => Some(text.clone()), _ => None }))
                    .unwrap_or_default();
                let worked = msgs.last().map(|m| m.created_at - msgs[0].created_at).filter(|d| d.num_seconds() >= 5).map(|d| {
                    let m = d.num_minutes();
                    if m == 0 { format!("worked {}s", d.num_seconds()) } else if m < 60 { format!("worked {m}m") } else { format!("worked {}h {}m", m / 60, m % 60) }
                });
                let when = crate::state::rel_time(msgs[0].created_at);
                NavItem {
                    ti: *i,
                    uid: t.user_id.clone().unwrap_or_default(),
                    prompt: lary_core::lsf::preview_line(&q, 300),
                    answer: lary_core::lsf::preview_line(&answer, 360),
                    meta: match worked { Some(w) => format!("{when} · {w}"), None => when },
                }
            })
            .collect();
        let running = app.is_active(&id);
        let waiting = running && s.messages.last().map(|m| m.role == Role::User).unwrap_or(false);
        let last_prompt = s.messages.iter().rev().find(|m| m.role == Role::User).map(|m| m.id.clone()).unwrap_or_default();
        (rows, nav, total, s.messages.is_empty(), waiting, (s.updated_at, last_prompt))
    };
    let first = total - rows.len();
    let running = app.is_active(&id);
    // The agent finished its reply; only background work keeps it running.
    let writing = running && !app.idle.read().contains(&id);
    let steering = app.steering.read().get(&id).cloned().unwrap_or_default();
    let (show_reasoning, fold_steps) = {
        let c = app.config.read();
        (c.settings.show_reasoning, c.settings.fold_steps)
    };
    let n_rows = rows.len();

    // Stick to the bottom while streaming unless the user scrolled up; jump
    // to the bottom when a session opens.
    let tid2 = tid.clone();
    use_effect(use_reactive!(|updated| {
        let (_, last_prompt) = updated;
        document::eval(&format!(
            r#"requestAnimationFrame(() => {{
                const el = document.getElementById('{tid2}');
                if (!el) return;
                if (!el.__wired) {{
                    el.__wired = true;
                    const nav = () => document.querySelector('.turn-nav[data-for="{tid2}"]');
                    // The prompt read last: the last one above the middle of
                    // the view, or at the very bottom, the last one in sight.
                    const current = () => {{
                        const box = el.getBoundingClientRect();
                        const line = box.top + el.clientHeight / 2;
                        const bottom = el.scrollHeight - el.scrollTop - el.clientHeight < 4;
                        let cur = null;
                        // (By each turn's own box, its prompt being at its
                        // top: the page skips turns out of sight, and asking
                        // where their prompts are would lay them out.)
                        for (const t of el.querySelectorAll(':scope > .transcript-inner > .turn')) {{
                            const r = t.getBoundingClientRect();
                            if (!(r.top <= line || (bottom && r.top < box.bottom))) break;
                            const m = t.querySelector(':scope > .user-msg[id^="m-"]');
                            if (m) cur = m.id.slice(2);
                        }}
                        const n = nav(); if (!n) return;
                        if (!cur) {{ const first = n.querySelector('[data-uid]'); cur = first && first.dataset.uid; }}
                        n.querySelectorAll('[data-uid]').forEach(d => d.classList.toggle('on', d.dataset.uid === cur));
                    }};
                    // A few times a second while it scrolls, not every frame.
                    let pending = false;
                    el.addEventListener('scroll', () => {{ if (!pending) {{ pending = true; setTimeout(() => {{ pending = false; current(); }}, 120); }} }}, {{ passive: true }});
                    el.__current = current;
                    // The timeline shows only with room beside the text: near
                    // it, it would sit on the agent's words.
                    const fit = () => {{
                        const n = nav(); const inner = el.querySelector('.transcript-inner');
                        if (!n || !inner) return;
                        const left = (n.offsetParent || el).getBoundingClientRect().left;
                        const text = inner.getBoundingClientRect().left + (parseFloat(getComputedStyle(inner).paddingLeft) || 0);
                        n.classList.toggle('tight', text - (left + 40) < 16);
                    }};
                    const ro = new ResizeObserver(fit);
                    ro.observe(el);
                    const inner0 = el.querySelector('.transcript-inner');
                    if (inner0) ro.observe(inner0);
                    fit();
                    const mark = () => {{ el.__userAt = performance.now(); }};
                    el.addEventListener('wheel', mark, {{ passive: true }});
                    el.addEventListener('touchmove', mark, {{ passive: true }});
                    el.addEventListener('keydown', mark);
                    // Following the newest: on at the bottom, off the moment
                    // the user scrolls up (wheel, keys, the bar), on again
                    // once they're back at the bottom.
                    el.__stick = !el.dataset.anchor;
                    let lastTop = el.scrollTop;
                    el.addEventListener('scroll', () => {{
                        const d = el.scrollHeight - el.scrollTop - el.clientHeight;
                        if (d <= 8) el.__stick = true;
                        else if (el.scrollTop < lastTop - 1) el.__stick = false;
                        lastTop = el.scrollTop;
                    }}, {{ passive: true }});
                    el.addEventListener('wheel', (e) => {{ if (e.deltaY < 0) el.__stick = false; }}, {{ passive: true }});
                    // Away from the newest: the button down to it shows. Near
                    // the top: earlier turns load (scroll anchoring keeps the
                    // view still). Where it was left is kept once it settles.
                    const look = () => {{
                        el.classList.toggle('away', el.scrollHeight - el.scrollTop - el.clientHeight >= 120);
                        if (el.scrollTop < 600 && !el.__more) {{
                            const b = el.querySelector(':scope > .transcript-inner > .load-earlier');
                            if (b) {{ el.__more = true; b.click(); setTimeout(() => {{ el.__more = false; }}, 400); }}
                        }}
                    }};
                    let settle = 0, looking = 0;
                    el.addEventListener('scroll', () => {{
                        if (!looking) looking = setTimeout(() => {{ looking = 0; look(); }}, 90);
                        clearTimeout(settle);
                        settle = setTimeout(() => {{
                            let kept = null;
                            if (el.scrollHeight - el.scrollTop - el.clientHeight >= 120) {{
                                const top = el.getBoundingClientRect().top;
                                const turns = el.querySelectorAll(':scope > .transcript-inner > .turn');
                                for (let i = 0; i < turns.length; i++) {{
                                    const r = turns[i].getBoundingClientRect();
                                    if (r.bottom > top) {{ kept = {{ turn: Number(el.dataset.first || 0) + i, offset: top - r.top }}; break; }}
                                }}
                            }}
                            if (window.__larySend) window.__larySend({{ t: 'scroll-kept', id: el.dataset.sid, kept }});
                        }}, 400);
                    }}, {{ passive: true }});
                    // Down to the newest: a glide, or a jump with reduced
                    // motion; it stops as soon as the user scrolls up.
                    el.__follow = () => {{
                        if (el.closest('.no-motion')) {{ el.scrollTop = el.scrollHeight; return; }}
                        if (el.__gliding) return;
                        // A line or two (a reply being written) at once, in
                        // the frame that drew it: no frame is asked for.
                        // More glides.
                        const d0 = el.scrollHeight - el.clientHeight - el.scrollTop;
                        if (d0 <= 1) return;
                        if (d0 <= 64) {{ el.scrollTop += d0; return; }}
                        el.__gliding = true;
                        const step = () => {{
                            const d = el.scrollHeight - el.clientHeight - el.scrollTop;
                            if (!el.__stick || d <= 1) {{ el.__gliding = false; return; }}
                            if (d <= 64) {{ el.scrollTop += d; el.__gliding = false; return; }}
                            el.scrollTop += Math.max(1, Math.ceil(d * 0.25));
                            requestAnimationFrame(step);
                        }};
                        requestAnimationFrame(step);
                    }};
                    // Whatever makes it grow (a reply or its thinking being
                    // written, output, an image loading) is followed.
                    el.__grow = new ResizeObserver(() => {{ if (el.__stick && el.dataset.fresh === '0') el.__follow(); }});
                }}
                const inner = el.querySelector('.transcript-inner');
                if (inner && el.__grown !== inner) {{ el.__grown = inner; el.__grow.observe(inner); }}
                // A new prompt sent: follow again, to show it and its answer.
                if (el.dataset.prompt !== '{last_prompt}') {{
                    if (el.dataset.prompt !== undefined) el.__stick = true;
                    el.dataset.prompt = '{last_prompt}';
                }}
                // Timeline: the dash nearest the pointer is "hot" (its card
                // shows); the card itself keeps it while being read.
                const tn = document.querySelector('.turn-nav[data-for="{tid2}"]');
                if (tn && !tn.__wired) {{
                    tn.__wired = true;
                    const hot = (it) => {{
                        tn.querySelectorAll('.tn-item.hot').forEach(x => {{ if (x !== it) x.classList.remove('hot'); }});
                        if (it) it.classList.add('hot');
                    }};
                    // Telescope: each dash's distance (in dashes) from the
                    // hot one sets its length, like a dock magnifying.
                    tn.addEventListener('pointermove', (e) => {{
                        if (e.target.closest && e.target.closest('.tn-card')) return;
                        const items = [...tn.querySelectorAll('.tn-item')];
                        let bi = -1, bd = 1e9;
                        items.forEach((it, i) => {{
                            const r = it.getBoundingClientRect();
                            const d = Math.abs(r.top + r.height / 2 - e.clientY);
                            if (d < bd) {{ bd = d; bi = i; }}
                        }});
                        items.forEach((it, i) => it.style.setProperty('--d', String(Math.min(Math.abs(i - bi), 6))));
                        tn.classList.add('scoping');
                        hot(items[bi] || null);
                    }});
                    tn.addEventListener('pointerleave', () => {{
                        tn.classList.remove('scoping');
                        tn.querySelectorAll('.tn-item').forEach(it => it.style.removeProperty('--d'));
                        hot(null);
                    }});
                    tn.addEventListener('click', (e) => {{
                        if (e.target.closest && e.target.closest('.tn-item')) return;
                        const h = tn.querySelector('.tn-item.hot');
                        if (h) h.click();
                    }});
                }}
                // (A few times a second while a reply is written, not at
                // every word.)
                if (el.__current && !el.__curDue) {{ el.__curDue = true; setTimeout(() => {{ el.__curDue = false; if (el.__current) el.__current(); }}, 120); }}
                // Opening a chat that was left scrolled up: back to that spot.
                if (el.dataset.fresh !== '0' && el.dataset.anchor && !el.__restored) {{
                    el.__restored = true;
                    const [t, o] = el.dataset.anchor.split(':').map(Number);
                    const at = () => el.querySelectorAll('.transcript-inner > .turn')[t - Number(el.dataset.first || 0)];
                    // The turn's top `o` px above the view's top, again for
                    // a moment while what's above it settles, unless the
                    // user scrolls meanwhile.
                    const put = () => {{ const turn = at(); if (turn) el.scrollTop += turn.getBoundingClientRect().top - el.getBoundingClientRect().top + o; }};
                    if (at()) {{
                        el.dataset.fresh = '0';
                        put();
                        const since = performance.now();
                        let n = 0;
                        const again = () => {{ if ((el.__userAt || 0) > since) return; put(); if (++n < 12) setTimeout(again, 80); }};
                        setTimeout(again, 80);
                        return;
                    }}
                }}
                // Opening a chat: at the bottom at once, following.
                if (el.dataset.fresh !== '0') {{
                    el.dataset.fresh = '0';
                    el.__stick = true;
                    el.scrollTop = el.scrollHeight;
                    return;
                }}
                if (el.__stick) el.__follow();
            }});"#
        ));
    }));

    let tid3 = tid.clone();
    rsx! {
        if nav.len() > 1 {
            // The prompt timeline: a dash per prompt. Anywhere
            // in its strip the nearest dash lights up with a card (prompt,
            // the answer it got, when); a click jumps there.
            div { class: "turn-nav", "data-for": "{tid}",
                for it in nav.iter().cloned() {
                    button {
                        key: "d-{it.ti}",
                        class: "tn-item",
                        "data-uid": "{it.uid}",
                        "aria-label": "{it.prompt}",
                        onclick: move |e| {
                            e.stop_propagation();
                            // Mount the turn first if it is above the loaded window.
                            if it.ti < first {
                                shown.set(total - it.ti);
                            }
                            let uid = it.uid.clone();
                            document::eval(&format!(
                                "setTimeout(() => {{ const m = document.getElementById('m-{uid}'); const t = m && (m.closest('.turn') || m); if (t) t.scrollIntoView({{block: 'start', behavior: 'auto'}}); }}, 30)"
                            ));
                        },
                        span { class: "tn-dash" }
                        span { class: "tn-card",
                            span { class: "tn-q", "{it.prompt}" }
                            if !it.answer.is_empty() {
                                span { class: "tn-a", "{it.answer}" }
                            }
                            span { class: "tn-meta", "{it.meta}" }
                        }
                    }
                }
            }
        }
        // Scrolling is the page's own (see the effect above): it costs the
        // app nothing until it settles, and then only where it was left.
        div { class: if kept.is_some() { "transcript away" } else { "transcript" }, id: "{tid}", "data-fresh": "1", "data-first": "{first}", "data-sid": "{id}",
            "data-anchor": kept.map(|k| format!("{}:{}", k.turn, k.offset)).unwrap_or_default(),
            // Clicking empty space or another message ends editing a prompt.
            onclick: move |_| {
                if app.editing.peek().msg.is_some() {
                    app.request_edit(None);
                }
            },
            div { class: "transcript-inner selectable",
                div { class: "spacer-msg" }
                if first > 0 {
                    button { class: "load-earlier", onclick: move |e| { e.stop_propagation(); shown.set(shown() + TURN_WINDOW * 4); },
                        "Show earlier messages ({first})"
                    }
                }
                if empty {
                    div { class: "empty-state", style: "padding-top: 80px;", "Send a message to get started" }
                }
                for (i, r) in rows.into_iter().enumerate() {
                    TurnView {
                        key: "{r.key}",
                        session_id: id.clone(),
                        index: first + i,
                        start: r.start,
                        end: r.end,
                        fp: r.fp,
                        started: r.started,
                        ended: r.ended,
                        live: writing && i + 1 == n_rows,
                        waiting: waiting && i + 1 == n_rows,
                        resting: running && !writing && i + 1 == n_rows,
                        show_reasoning,
                        fold_steps,
                    }
                }
                // Messages sent into the running turn, shown at once and
                // greyed until the agent reads them.
                for q in steering.iter() {
                    div { key: "steer-{q.id}", class: "user-msg pending", title: "Sent into the running turn: the agent reads it at its next step",
                        div { class: "user-card short", dir: "auto",
                            // Take it back while the agent hasn't read it.
                            button { class: "icon-btn sm steer-x", title: "Take it back into the box",
                                disabled: taking_back.contains(&q.id),
                                onclick: {
                                    let (sid, key) = (id.clone(), q.id);
                                    move |e: MouseEvent| { e.stop_propagation(); app.unsteer(&sid, key); }
                                },
                                Icon { i: I::X, size: 12 }
                            }
                            if q.attachments.iter().any(|a| matches!(a, Part::Image { .. })) {
                                div { class: "msg-images",
                                    for (i, a) in q.attachments.iter().enumerate().filter(|(_, a)| matches!(a, Part::Image { .. })) {
                                        if let Some(src) = crate::state::image_src(a) { img { key: "{i}", src: "{src}" } }
                                    }
                                }
                            }
                            super::mentions::PromptText { text: q.text.clone() }
                        }
                        div { class: "pending-note", super::loaders::Orbit { size: 11 } if taking_back.contains(&q.id) { "Taking it back…" } else { "Sending into this turn…" } }
                    }
                }
            }
            // Sticky inside the scroller: always just above the composer,
            // however tall the composer grows; there while it's scrolled
            // away from the newest (`away`, set by the page).
            div { class: "scroll-bottom",
                button { class: "round-btn", title: "Scroll to bottom",
                    onclick: move |e| {
                        e.stop_propagation();
                        document::eval(&format!("const el = document.getElementById('{tid3}'); el && el.scrollTo({{top: el.scrollHeight}});"));
                    },
                    Icon { i: I::ArrowDown, size: 15 }
                }
            }
        }
    }
}

/// One prompt and everything the agent(s) did in response, as it's drawn:
/// in rounds, each with its newest steps only (see [`STEP_WINDOW`]).
struct Drawn {
    user: Option<Message>,
    /// Lary's notes before the replies, and after them (one that came
    /// after the agent's words, like "Interrupted when Lary closed",
    /// shows after them).
    system: Vec<Message>,
    after: Vec<Message>,
    segs: Vec<Seg>,
    feedback: String,
    /// Stopped by the user, or failed, before the agent finished.
    stopped: bool,
    /// The last reply's id and, once the turn is over, its words.
    last: Option<(String, String)>,
}

/// How many of a round's `total` steps stay out of the page: all but its
/// newest [`STEP_WINDOW`] and the `more` asked for by hand. The cut moves a
/// block at a time (so steps leave the page now and then, not one with each
/// that comes). `held` is where it was while the reader is inside the turn:
/// nothing they may be reading goes, until far more than a page holds well.
fn hidden_steps(total: usize, more: usize, held: Option<usize>) -> usize {
    let block = |n: usize| n / STEP_BLOCK * STEP_BLOCK;
    let want = block(total.saturating_sub(STEP_WINDOW + more));
    match held {
        Some(h) => want.min(h).max(block(total.saturating_sub(STEP_HELD_MAX + more))),
        None => want,
    }
}

/// Turn `start..end` of `s` as it's drawn. Only what shows is copied out of
/// the chat: a turn that took thousands of steps costs what its newest few
/// cost, each time it's drawn. `hide` says how many of a round's steps
/// (its id, how many it has) stay out.
#[allow(clippy::too_many_arguments)]
fn draw_turn(
    s: &lary_core::Session,
    start: usize,
    end: usize,
    started: chrono::DateTime<chrono::Utc>,
    ended: chrono::DateTime<chrono::Utc>,
    live: bool,
    waiting: bool,
    hide: &mut dyn FnMut(&str, usize) -> usize,
) -> Drawn {
    let end = end.min(s.messages.len());
    let start = start.min(end);
    let mut user = None;
    let (mut system, mut after) = (Vec::new(), Vec::new());
    let mut replies: Vec<&Message> = Vec::new();
    for m in &s.messages[start..end] {
        match m.role {
            Role::User if user.is_none() => user = Some(m.clone()),
            Role::System if replies.is_empty() => system.push(m.clone()),
            Role::System => after.push(m.clone()),
            _ => replies.push(m),
        }
    }
    let last = replies.last().copied();
    let feedback = last.and_then(|m| s.extra.get(&format!("feedback:{}", m.id))).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let stopped = last.is_some_and(|m| s.extra.contains_key(&format!("stopped:{}", m.id)));
    let key = user.as_ref().map(|m| m.id.clone()).or_else(|| replies.first().map(|m| m.id.clone())).unwrap_or_default();
    let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).ok().map(|t| t.with_timezone(&chrono::Utc));
    // The turn in rounds: each time the agent gave its answer and rested on
    // work it started, then went on, a round ends. Each folds on its own
    // under "Worked for …", its answer below it.
    let mut segs: Vec<Seg> = Vec::new();
    let (mut from, mut t0) = ((0usize, 0usize), started);
    for (mi, m) in replies.iter().enumerate() {
        // Where the reply rested with its answer given (and went on later).
        let rounds: Vec<crate::state::Round> = s.extra.get(&format!("rounds:{}", m.id)).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        for r in rounds {
            let to = (mi, r.at.min(m.parts.len()));
            let rested = at(&r.rested).unwrap_or(ended);
            if to <= from {
                continue;
            }
            let id = format!("{key}@{}.{}", from.0, from.1);
            segs.push(cut(&replies, &ranges(&replies, from, Some(to)), id, (rested - t0).num_seconds(), true, false, hide));
            from = to;
            t0 = r.resumed.as_deref().and_then(at).unwrap_or(rested);
        }
    }
    let rest = ranges(&replies, from, None);
    if !rest.is_empty() || segs.is_empty() || live || waiting {
        let id = format!("{key}@{}.{}", from.0, from.1);
        // A round after a rest is timed from when it went on: one under a
        // second still shows its time ("Worked for 1s"), not a bare "Worked".
        let secs = (ended - t0).num_seconds();
        let secs = if from != (0, 0) { secs.max(1) } else { secs };
        segs.push(cut(&replies, &rest, id, secs, false, true, hide));
    } else if let Some(seg) = segs.last_mut() {
        // Rested and nothing since: that round is the one now (still
        // "Working" while its work runs).
        seg.complete = false;
        if let (Some(m), Some(shown)) = (last, seg.replies.last_mut()) {
            shown.usage = m.usage.clone();
        }
    }
    // The first round keeps the turn's own key (what was opened by hand
    // before rounds were told apart stays so).
    if let Some(seg) = segs.first_mut() {
        seg.store = key.clone();
    }
    let last = last.map(|m| (m.id.clone(), if live { String::new() } else { m.text() }));
    Drawn { user, system, after, segs, feedback, stopped, last }
}

/// A part as the chat draws it: a subagent call with a digest of its
/// transcript (what its card shows: model, steps, context, what it's doing)
/// in place of the transcript itself. Its card shows none of its words (its
/// tab reads them from the chat), and a transcript the page holds a copy of
/// would have to be copied again each time the subagent does something.
fn lite_part(p: &Part) -> Part {
    match p {
        Part::Tool(t) if !t.subagent.is_empty() => {
            let mut c = t.clone();
            c.subagent = lary_core::lsf::digest(t);
            Part::Tool(c)
        }
        p => p.clone(),
    }
}

fn worked_for(secs: i64) -> String {
    if secs <= 0 {
        String::new()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// One round of a turn: what the agent did until it gave an answer and
/// rested (or until now).
struct Seg {
    /// Its component key: where in the replies it starts.
    id: String,
    /// The key its opened/folded state is kept under.
    store: String,
    /// Its replies, from the first step drawn.
    replies: Vec<Message>,
    /// For each of those: which of the turn's replies it is, and where its
    /// first part here sits in that reply (so a part keeps its key as the
    /// cut moves).
    at: Vec<(usize, usize)>,
    /// Steps before the ones drawn.
    hidden: usize,
    /// The errors among those (a folded round shows its errors).
    errors: Vec<Part>,
    secs: i64,
    /// An earlier round: the agent went on after it.
    complete: bool,
}

/// The replies' parts from `from` up to `to` (message, part), or to the
/// end: for each reply with any, which it is and its parts' range.
fn ranges(replies: &[&Message], from: (usize, usize), to: Option<(usize, usize)>) -> Vec<(usize, usize, usize)> {
    let to = to.unwrap_or((replies.len(), 0));
    let mut out = Vec::new();
    for (mi, m) in replies.iter().enumerate() {
        if mi < from.0 || mi > to.0 || (mi == to.0 && to.1 == 0) {
            continue;
        }
        let a = if mi == from.0 { from.1.min(m.parts.len()) } else { 0 };
        let b = if mi == to.0 { to.1.min(m.parts.len()) } else { m.parts.len() };
        if a >= b && !(a == 0 && m.parts.is_empty()) {
            continue;
        }
        out.push((mi, a, b.max(a)));
    }
    out
}

/// A round over `ranges` of the replies, with the steps `hide` leaves in.
/// A message cut short keeps its own id; its usage (the turn's model, tokens
/// and cost, shown once) stays only with the round that ends the turn.
fn cut(replies: &[&Message], ranges: &[(usize, usize, usize)], id: String, secs: i64, complete: bool, keep_usage: bool, hide: &mut dyn FnMut(&str, usize) -> usize) -> Seg {
    let total: usize = ranges.iter().map(|r| r.2 - r.1).sum();
    let hidden = hide(&id, total).min(total);
    let mut skip = hidden;
    let mut seg = Seg { store: id.clone(), id, replies: Vec::new(), at: Vec::new(), hidden, errors: Vec::new(), secs, complete };
    for &(mi, a, b) in ranges {
        let m = replies[mi];
        let first = (a + skip).min(b);
        seg.errors.extend(m.parts[a..first].iter().filter(|p| matches!(p, Part::Error { .. })).cloned());
        if skip > 0 && first == b {
            skip -= b - a;
            continue;
        }
        skip = 0;
        seg.replies.push(Message {
            id: m.id.clone(),
            parent_id: m.parent_id.clone(),
            role: m.role,
            created_at: m.created_at,
            agent: m.agent.clone(),
            model: m.model.clone(),
            parts: m.parts[first..b].iter().map(lite_part).collect(),
            usage: if keep_usage { m.usage.clone() } else { None },
            sidechain: m.sidechain,
            native_id: m.native_id.clone(),
        });
        seg.at.push((mi, first));
    }
    seg
}

/// A round's steps, folded under "Worked for …" (or "Working" while what it
/// started runs on) once it gave its answer, with the answer drawn out
/// below; open while it's written, or when it was stopped before the end.
/// Opened or folded by hand, it stays so, kept with the chat.
#[component]
fn Segment(
    session_id: String,
    id: String,
    store: String,
    replies: Vec<Message>,
    at: Vec<(usize, usize)>,
    hidden: usize,
    errors: Vec<Part>,
    /// Earlier steps asked for by hand, by round.
    more: Signal<HashMap<String, usize>>,
    secs: i64,
    complete: bool,
    live: bool,
    waiting: bool,
    resting: bool,
    stopped: bool,
    show_reasoning: bool,
    fold_steps: bool,
) -> Element {
    let _m = crate::perf::mark("draw: round");
    let mut chosen = use_signal(|| None::<bool>);
    let mut more = more;
    // The answer: the last text, when nothing the agent did came after it
    // (words before a step are narration, not the answer).
    let mut final_at: Option<(usize, usize)> = None;
    for (mi, m) in replies.iter().enumerate().rev() {
        if let Some(pi) = m.parts.iter().rposition(|p| matches!(p, Part::Text { text } if !text.trim().is_empty())) {
            final_at = Some((mi, pi));
            break;
        }
    }
    let work_after = |(fmi, fpi): (usize, usize)| replies.iter().enumerate().any(|(mi, m)| m.parts.iter().enumerate().any(|(pi, p)| (mi, pi) > (fmi, fpi) && matches!(p, Part::Tool(_) | Part::Plan { .. })));
    // Folded once the agent gave its answer: an earlier round always; the
    // round now when the agent finished, or rests on work still running
    // ("Working"). Not while it writes, nor when it was stopped first.
    let finished = (complete || (!live && !stopped)) && final_at.is_some_and(|f| !work_after(f));
    let final_at = final_at.filter(|_| finished);
    let has_work = hidden > 0 || replies.iter().enumerate().any(|(mi, m)| m.parts.iter().enumerate().any(|(pi, p)| Some((mi, pi)) != final_at && !matches!(p, Part::Error { .. })));
    let working = resting && !complete;
    let label = match worked_for(secs) {
        _ if working => "Working".to_string(),
        s if s.is_empty() || secs > 6 * 3600 => "Worked".to_string(),
        s => format!("Worked for {s}"),
    };
    let open = chosen().or_else(|| turns_open(&session_id).into_iter().find(|(k, _)| *k == store).map(|(_, o)| o)).unwrap_or(!(finished && fold_steps));
    let final_mi = final_at.map(|(mi, _)| mi);
    // "Planning next moves": from sending until the agent answers, and
    // between its steps. One row in one place inside the turn, so it never
    // jumps when the first reply arrives.
    let planning = !complete
        && match replies.last() {
            None => waiting,
            Some(m) => live && !last_is_live(m),
        };
    // What a folded round shows: its errors and its answer, by when they came.
    let mut shown: Vec<(usize, usize)> = replies
        .iter()
        .enumerate()
        .flat_map(|(mi, m)| m.parts.iter().enumerate().filter(|(_, p)| matches!(p, Part::Error { .. })).map(move |(pi, _)| (mi, pi)))
        .collect();
    shown.extend(final_at);
    shown.sort();
    let folded: Vec<(String, Part)> = errors
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("e-{store}-h{i}"), p.clone()))
        .chain(shown.into_iter().map(|(mi, pi)| {
            let (rmi, base) = at.get(mi).copied().unwrap_or((mi, 0));
            (if Some((mi, pi)) == final_at { format!("f-{store}") } else { format!("e-{store}-{rmi}-{}", base + pi) }, replies[mi].parts[pi].clone())
        }))
        .collect();
    let n = replies.len();
    rsx! {
        // While it runs the steps show as they come, with no heading; once
        // it rests or ends "Worked for …" heads them. The steps stay the
        // same components when it ends, so nothing is made again.
        if has_work && !live {
            div { class: "step worked",
                onclick: {
                    let (sid, key) = (session_id.clone(), store.clone());
                    move |_| {
                        chosen.set(Some(!open));
                        set_turn_open(&sid, &key, !open);
                    }
                },
                span { class: if working { "verb shimmer" } else { "verb" }, "{label}" if working { {light(&label)} } }
                span { class: "chev", if open { Icon { i: I::ChevronDown, size: 12 } } else { Icon { i: I::ChevronRight, size: 12 } } }
            }
        }
        // The steps: in sight while it runs, then folded (they slide shut);
        // once the answer is given it's below them, never in.
        super::Collapse { open: live || open, class: "trace".to_string(),
            // The newest steps; a long round shows earlier ones on demand.
            if hidden > 0 {
                button { class: "load-earlier",
                    onclick: {
                        let id = id.clone();
                        move |e: MouseEvent| {
                            e.stop_propagation();
                            *more.write().entry(id.clone()).or_default() += STEP_WINDOW * 3;
                        }
                    },
                    "Show {hidden} earlier steps"
                }
            }
            for (mi, m) in replies.iter().enumerate() {
                AssistantMessage { key: "{at[mi].0}-{m.id}", session_id: session_id.clone(), msg: m.clone(), base: at[mi].1, streaming: live && mi + 1 == n, show_reasoning, planning: false,
                    skip_final: finished && Some(mi) == final_mi, drop_errors: finished }
            }
        }
        if planning {
            div { class: "thinking-row", span { class: "shimmer", "Planning next moves" {light("Planning next moves")} } }
        }
        if finished {
            // The answer and any errors, in the order they happened (a limit
            // hit after the answer shows after it).
            for (k, part) in folded {
                PartView {
                    key: "{k}",
                    session_id: session_id.clone(),
                    part,
                    live: false,
                    show_reasoning,
                }
            }
        }
    }
}

/// A turn. Reads its messages without subscribing: it re-renders only when
/// its fingerprint (`fp`) or liveness changes.
#[component]
fn TurnView(
    session_id: String,
    /// Which of the chat's turns it is.
    index: usize,
    start: usize,
    end: usize,
    fp: u64,
    started: chrono::DateTime<chrono::Utc>,
    ended: chrono::DateTime<chrono::Utc>,
    live: bool,
    /// The prompt is sent and the agent hasn't answered yet.
    #[props(default)]
    waiting: bool,
    /// The agent finished its reply but work it started still runs.
    #[props(default)]
    resting: bool,
    show_reasoning: bool,
    /// Finished turns start folded (Settings → Agents).
    #[props(default = true)]
    fold_steps: bool,
) -> Element {
    let _m = crate::perf::mark("draw: turn");
    let app = use_app();
    let _ = fp;
    // Earlier steps asked for by hand, by round; and where each round's cut
    // was, which holds while the reader is inside this turn.
    let more = use_signal(HashMap::<String, usize>::new);
    let cuts = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(HashMap::<String, usize>::new())));
    let held = crate::keep::value::<Scrolled>(&session_id, "scroll").is_some_and(|k| k.turn == index);
    let asked = more.read().clone();
    let Some(turn) = app.peek_session(&session_id, |s| {
        let mut cuts = cuts.borrow_mut();
        draw_turn(s, start, end, started, ended, live, waiting, &mut |id, total| {
            let hidden = hidden_steps(total, asked.get(id).copied().unwrap_or(0), cuts.get(id).copied().filter(|_| held));
            cuts.insert(id.to_string(), hidden);
            hidden
        })
    }) else {
        return rsx! {};
    };
    let (feedback, stopped) = (turn.feedback, turn.stopped);
    let n_segs = turn.segs.len();
    let last_reply = turn.last;
    // Each turn is its own box so its sticky prompt card scrolls away when
    // the next prompt arrives (instead of stacking under it).
    rsx! {
        div { class: if live { "turn live" } else { "turn" },
        if let Some(u) = turn.user {
            UserMessage { key: "{u.id}", session_id: session_id.clone(), msg: u }
        }
        for m in turn.system.iter() {
            for p in m.parts.iter() {
                match p {
                    Part::Notice { text } | Part::Text { text } => rsx! { div { class: "notice", "{text}" } },
                    _ => rsx! {},
                }
            }
        }
        for (k, seg) in turn.segs.into_iter().enumerate() {
            {
                let now = k + 1 == n_segs;
                rsx! {
                    Segment {
                        key: "{seg.id}",
                        session_id: session_id.clone(),
                        id: seg.id,
                        store: seg.store,
                        replies: seg.replies,
                        at: seg.at,
                        hidden: seg.hidden,
                        errors: seg.errors,
                        more,
                        secs: seg.secs,
                        complete: seg.complete,
                        live: live && now,
                        waiting: waiting && now,
                        resting: resting && now,
                        stopped: stopped && now,
                        show_reasoning,
                        fold_steps,
                    }
                }
            }
        }
        for m in turn.after.iter() {
            for p in m.parts.iter() {
                match p {
                    Part::Notice { text } | Part::Text { text } => rsx! { div { class: "notice", "{text}" } },
                    _ => rsx! {},
                }
            }
        }
        if !live {
            if let Some((mid, text)) = last_reply {
                {
                    let fb = feedback.clone();
                    let (sid1, sid2, sid3, mid1, mid2, mid3) = (session_id.clone(), session_id.clone(), session_id.clone(), mid.clone(), mid.clone(), mid);
                    let when = crate::state::rel_time(ended);
                    let ago = if when == "now" { "just now".to_string() } else { format!("{when} ago") };
                    let up = fb == "up";
                    let down = fb == "down";
                    rsx! {
                        div { class: "msg-actions",
                            button { class: if up { "icon-btn on" } else { "icon-btn" }, title: "Good response",
                                onclick: move |_| app.set_feedback(&sid1, &mid1, if up { None } else { Some("up") }),
                                Icon { i: I::ThumbsUp, size: 14, stroke: 1.5 }
                            }
                            button { class: if down { "icon-btn on" } else { "icon-btn" }, title: "Bad response",
                                onclick: move |_| app.set_feedback(&sid2, &mid2, if down { None } else { Some("down") }),
                                Icon { i: I::ThumbsDown, size: 14, stroke: 1.5 }
                            }
                            super::CopyButton { text: text.clone() }
                            button { class: "icon-btn", title: "Fork from here",
                                onclick: move |_| app.fork(&sid3, Some(mid3.clone())),
                                Icon { i: I::Fork, size: 14, stroke: 1.5 }
                            }
                            span { class: "when", "{ago}" }
                        }
                    }
                }
            }
        }
        }
    }
}

/// Turns of chat `chat` opened (or, if watched, folded) by hand.
fn turns_open(chat: &str) -> Vec<(String, bool)> {
    crate::keep::value(chat, "turns").unwrap_or_default()
}

fn set_turn_open(chat: &str, key: &str, open: bool) {
    let mut v = turns_open(chat);
    v.retain(|(k, _)| k != key);
    v.push((key.to_string(), open));
    if v.len() > 300 {
        v.drain(..v.len() - 300);
    }
    crate::keep::set_value(chat, "turns", &v);
}

#[component]
pub fn UserMessage(session_id: String, msg: Message) -> Element {
    let mut app = use_app();
    let mut expanded = use_signal(|| false);
    let mid_m = msg.id.clone();
    // Only this message re-renders when editing starts or stops.
    let editing = use_memo(move || app.editing.read().msg.as_deref() == Some(mid_m.as_str()));
    // Once edited, the card stays put when it goes back: it doesn't slide in
    // again like a new message.
    let mut was_editing = use_signal(|| false);
    let edit_box = format!("edit-{}", msg.id);
    use_effect(move || {
        if editing() {
            was_editing.set(true);
            // Typing goes straight into it, after its text.
            document::eval(&format!(
                "requestAnimationFrame(() => {{ const t = document.getElementById('{edit_box}'); if (t) {{ t.focus({{ preventScroll: true }}); const n = t.value.length; t.setSelectionRange(n, n); }} }})"
            ));
        }
    });
    let text = msg.text();
    if let Some(note) = task_notification_note(&text) {
        return rsx! { div { class: "notice task-note", id: "m-{msg.id}", Icon { i: I::Bot, size: 12, stroke: 1.5 } "{note}" } };
    }
    let (quote, body) = split_quote(&text);
    // Mentioned chats, files and skills show as objects in place, not as the
    // raw tokens and context blocks that were sent to the agent.
    let plain = super::mentions::split_mentions(&body).0;
    let mid = msg.id.clone();
    let mut attachments: Vec<String> = msg
        .parts
        .iter()
        .filter_map(|p| match p {
            Part::File { path, text: Some(_), .. } => Some(path.clone()),
            Part::File { path, .. } => Some(short_path(path)),
            _ => None,
        })
        .collect();
    let mut images: Vec<String> = Vec::new();
    for p in msg.parts.iter().filter(|p| matches!(p, Part::Image { .. })) {
        match (crate::state::image_src(p), p) {
            (Some(src), _) => images.push(src),
            // A pasted image whose file is gone (temp files) still shows by name.
            (None, Part::Image { source: MediaSource::Path { path }, .. }) => attachments.push(short_path(path)),
            _ => {}
        }
    }
    let short = plain.lines().count() <= 4 && plain.len() < 360;
    let text2 = text.clone();
    let (sid_e, mid_e) = (session_id.clone(), mid.clone());
    if editing() {
        let st = app.editing.read().clone();
        let confirm = st.confirm.is_some();
        let agent_label = app.peek_session(&session_id, |s| {
            let m = s.model.clone().filter(|m| m != "default").unwrap_or_else(|| "Auto".into());
            format!("{} · {}", s.agent.display_name(), m)
        });
        let resend = move |sid: &str, mid: &str| {
            let (t, a, chips) = {
                let e = app.editing.peek();
                (e.draft.clone(), e.attachments.clone(), e.mentions.clone())
            };
            let cwd = app.peek_session(sid, |s| s.cwd()).flatten();
            let t = super::mentions::expand(&app, &chips, &t, cwd.as_deref());
            app.set_edit(None);
            app.edit_and_resend(sid, mid, t, a);
        };
        // The card itself turns editable: its images and files stay in it
        // (removable), the text becomes a text box in place.
        return rsx! {
            div { class: if confirm { "user-msg editing confirming" } else { "user-msg editing" }, id: "m-{msg.id}",
                onclick: move |e| e.stop_propagation(),
                div { class: "user-card editing", dir: "auto",
                    if st.attachments.iter().any(|a| matches!(a, Part::Image { .. })) {
                        div { class: "msg-images",
                            for (i, a) in st.attachments.iter().enumerate().filter(|(_, a)| matches!(a, Part::Image { .. })) {
                                div { key: "{i}", class: "edit-thumb",
                                    if let Some(src) = crate::state::image_src(a) { img { src: "{src}" } } else { Icon { i: I::Image, size: 18 } }
                                    button { class: "x", title: "Remove", onclick: move |_| { app.editing.write().attachments.remove(i); }, Icon { i: I::X, size: 11 } }
                                }
                            }
                        }
                    }
                    div { class: "tok-field",
                    super::mentions::TokenBackdrop { text: st.draft.clone(), chips: st.mentions.clone() }
                    textarea {
                        id: "edit-{msg.id}",
                        class: "edit-input tok-input",
                        dir: "auto",
                        spellcheck: "false",
                        value: "{st.draft}",
                        autofocus: true,
                        oninput: move |e| app.editing.write().draft = e.value(),
                        onkeydown: move |e| {
                            if e.key() == Key::Escape {
                                e.stop_propagation();
                                if app.editing.peek().confirm.is_some() {
                                    app.editing.write().confirm = None;
                                } else {
                                    app.request_edit(None);
                                }
                            }
                            if e.key() == Key::Enter && !e.modifiers().shift() {
                                e.prevent_default();
                                resend(&sid_e, &mid_e);
                            }
                        },
                    }
                    }
                    if st.attachments.iter().any(|a| matches!(a, Part::File { .. })) {
                        div { class: "attach-row",
                            for (i, a) in st.attachments.iter().enumerate() {
                                if let Part::File { path, text, .. } = a {
                                    span { key: "{i}", class: "attach-chip", title: "{path}",
                                        Icon { i: if text.is_some() { I::Lines } else { I::Paperclip }, size: 11 }
                                        span { class: "ellipsis", if text.is_some() { "{path}" } else { "{short_path(path)}" } }
                                        button { class: "x", title: "Remove", onclick: move |_| { app.editing.write().attachments.remove(i); }, Icon { i: I::X, size: 10 } }
                                    }
                                }
                            }
                        }
                    }
                    if confirm {
                        div { class: "edit-confirm",
                            Icon { i: I::Alert, size: 14 }
                            span { class: "grow", "Discard your changes to this message?" }
                            button { class: "ghost-btn",
                                onclick: move |_| {
                                    app.editing.write().confirm = None;
                                    document::eval("document.querySelector('.user-msg.editing textarea')?.focus()");
                                },
                                "Keep editing"
                            }
                            button { class: "danger-btn",
                                onclick: move |_| {
                                    let next = app.editing.peek().confirm.clone().flatten();
                                    app.set_edit(next);
                                },
                                "Discard"
                            }
                        }
                    } else {
                        div { class: "edit-foot",
                            span { class: "faint edit-hint", "Resend from here: the replies after it are replaced · Esc cancels" }
                            div { class: "grow" }
                            if let Some(l) = agent_label { span { class: "picker", style: "cursor: default;", span { class: "lb sub", "{l}" } } }
                            button { class: "ghost-btn", style: "border: none;", onclick: move |_| app.request_edit(None), "Cancel" }
                            button { class: "send-btn ready", title: "Resend (Enter)",
                                onclick: {
                                    let (s, m) = (session_id.clone(), mid.clone());
                                    move |_| resend(&s, &m)
                                },
                                Icon { i: I::ArrowUp, size: 15, stroke: 2.2 }
                            }
                        }
                    }
                }
            }
        };
    }
    let mid_c = msg.id.clone();
    // The prompt's images and files, edited with it.
    let atts_e: Vec<Part> = msg.parts.iter().filter(|p| matches!(p, Part::Image { .. } | Part::File { .. })).cloned().collect();
    // At most a few lines tall until double-clicked; longer prompts fade out.
    let mut card_class = String::from("user-card");
    if expanded() {
        card_class.push_str(" expanded");
    } else if short {
        card_class.push_str(" short");
    }
    if !images.is_empty() {
        card_class.push_str(" has-images");
    }
    rsx! {
        div { class: if was_editing() { "user-msg still" } else { "user-msg" }, id: "m-{msg.id}",
            div {
                class: card_class,
                dir: "auto",
                title: "Click to edit · double-click to expand",
                onclick: move |e| {
                    e.stop_propagation();
                    app.request_edit(Some((mid_c.clone(), text2.clone(), atts_e.clone())));
                },
                ondoubleclick: move |e| { e.stop_propagation(); expanded.toggle(); },
                // Images first, as small thumbnails (click to view).
                if !images.is_empty() {
                    div { class: "msg-images",
                        for (i, src) in images.into_iter().enumerate() {
                            img { key: "{i}", src: "{src}",
                                onclick: move |e| { e.stop_propagation(); app.ui.write().lightbox = Some(src.clone()); },
                            }
                        }
                    }
                }
                if let Some(q) = quote {
                    span { class: "q", Icon { i: I::Quote, size: 13 } "\u{201c}{q}\u{201d} " }
                }
                super::mentions::PromptText { text: body.clone() }
                if !attachments.is_empty() {
                    div { class: "attach-row",
                        for a in attachments {
                            span { class: "attach-chip", Icon { i: I::Paperclip, size: 11 } span { class: "ellipsis", "{a}" } }
                        }
                    }
                }
            }
        }
    }
}

/// "Background task finished · …" for a prompt that is only a Claude Code
/// `<task-notification>` envelope.
fn task_notification_note(text: &str) -> Option<String> {
    let t = text.trim();
    if !t.starts_with("<task-notification>") {
        return None;
    }
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let i = t.find(&open)? + open.len();
        let j = t[i..].find(&close)? + i;
        Some(t[i..j].trim().to_string())
    };
    let status = tag("status").unwrap_or_else(|| "finished".into());
    let summary = tag("summary").or_else(|| tag("task-id")).unwrap_or_default();
    Some(if summary.is_empty() { format!("Background task {status}") } else { format!("Background task {status} · {summary}") })
}

/// Leading `> quoted` lines (or Cursor's ```chat_selection block) →
/// (quote, rest).
fn split_quote(text: &str) -> (Option<String>, String) {
    if let Some(start) = text.find("```chat_selection") {
        let after = &text[start + 17..];
        let end = after.find("```").unwrap_or(after.len());
        let block = &after[..end];
        let sel = block
            .find("selected_text:")
            .map(|i| block[i + 14..].trim().to_string())
            .unwrap_or_else(|| block.trim().to_string());
        let rest = format!("{}{}", &text[..start], after.get(end + 3..).unwrap_or(""));
        let mut quote = sel.split_whitespace().collect::<Vec<_>>().join(" ");
        if quote.chars().count() > 60 {
            quote = quote.chars().take(57).collect::<String>() + "…";
        }
        return (Some(quote), rest.trim().to_string());
    }
    let mut q = Vec::new();
    let mut rest = Vec::new();
    let mut in_quote = true;
    for l in text.lines() {
        if in_quote && l.starts_with("> ") {
            q.push(l[2..].trim().to_string());
        } else if in_quote && l.trim().is_empty() && !q.is_empty() {
            in_quote = false;
        } else {
            in_quote = false;
            rest.push(l);
        }
    }
    if q.is_empty() {
        return (None, text.to_string());
    }
    let mut quote = q.join(" ");
    if quote.chars().count() > 60 {
        quote = quote.chars().take(57).collect::<String>() + "…";
    }
    (Some(quote), rest.join("\n"))
}

/// A part, or a run of exploration tools collapsed into one step.
#[derive(Clone, PartialEq)]
enum Item {
    Part(Part),
    Explore(Vec<ToolCall>),
}

fn is_explore(t: &ToolCall) -> bool {
    matches!(t.kind, ToolKind::Read | ToolKind::Search | ToolKind::Fetch | ToolKind::WebSearch) && t.diffs.is_empty()
}

/// What a reply's parts draw as, each with where it starts among them.
fn group_parts(parts: &[(usize, &Part)]) -> Vec<(usize, Item)> {
    // Only the newest to-do list of a message is shown: each update repeats
    // it, and imports keep both the list and the call that wrote it.
    let is_todo = |p: &Part| matches!(p, Part::Plan { .. }) || matches!(p, Part::Tool(t) if t.kind == ToolKind::Todo);
    let last_todo = parts.iter().rposition(|(_, p)| is_todo(p));
    let mut out: Vec<(usize, Item)> = Vec::new();
    for (k, (i, p)) in parts.iter().enumerate() {
        match p {
            Part::Tool(t) if t.kind == ToolKind::Think => {}
            p if is_todo(p) && Some(k) != last_todo => {}
            Part::Tool(t) if is_explore(t) => match out.last_mut() {
                Some((_, Item::Explore(v))) => v.push(t.clone()),
                _ => out.push((*i, Item::Explore(vec![t.clone()]))),
            },
            other => out.push((*i, Item::Part((*other).clone()))),
        }
    }
    out
}

#[component]
pub fn AssistantMessage(
    session_id: String,
    msg: Message,
    /// Where `msg`'s first part sits in the whole reply (when only its
    /// newest parts are drawn): each part's key counts from there, so it
    /// stays the same part as earlier ones leave.
    #[props(default)]
    base: usize,
    streaming: bool,
    show_reasoning: bool,
    #[props(default = false)] skip_final: bool,
    #[props(default = false)] drop_errors: bool,
    /// Show "Planning next moves" while it streams (a turn shows its own).
    #[props(default = true)]
    planning: bool,
) -> Element {
    let _m = crate::perf::mark("draw: reply");
    // Inside "Worked for…": everything except the answer and errors (those
    // show below the folded steps instead).
    let answer = if skip_final { msg.parts.iter().rposition(|p| matches!(p, Part::Text { text } if !text.trim().is_empty())) } else { None };
    let no_errors = drop_errors || skip_final;
    let parts: Vec<(usize, &Part)> = msg.parts.iter().enumerate().filter(|(i, p)| Some(*i) != answer && !(no_errors && matches!(p, Part::Error { .. }))).collect();
    let items = group_parts(&parts);
    let n = items.len();
    let meta = msg.usage.as_ref().map(|u| {
        let mut bits = Vec::new();
        if let Some(m) = &msg.model {
            bits.push(m.clone());
        }
        let toks = u.total_tokens();
        if toks > 0 {
            bits.push(format!("{} tokens", human_count(toks)));
        }
        if let Some(c) = u.cost_usd {
            bits.push(format!("${c:.2}"));
        }
        bits.join(" · ")
    });
    rsx! {
        div { class: "a-block",
            for (k, (i, it)) in items.into_iter().enumerate() {
                match it {
                    Item::Explore(tools) => rsx! { ExploreGroup { key: "{msg.id}-{base + i}", tools } },
                    Item::Part(p) => rsx! {
                        PartView {
                            key: "{msg.id}-{base + i}",
                            session_id: session_id.clone(),
                            part: p,
                            live: streaming && k + 1 == n,
                            show_reasoning,
                        }
                    },
                }
            }
            if planning && streaming && !last_is_live(&msg) {
                div { class: "thinking-row", span { class: "shimmer", "Planning next moves" {light("Planning next moves")} } }
            }
            if let Some(m) = meta.filter(|m| !m.is_empty() && !streaming && skip_final) {
                div { class: "turn-meta", "{m}" }
            }
        }
    }
}

/// Whether the last part already shows its own live indicator.
fn last_is_live(m: &Message) -> bool {
    match m.parts.last() {
        Some(Part::Tool(t)) => matches!(t.status, ToolStatus::Running | ToolStatus::Pending),
        Some(Part::Reasoning { duration_ms: None, .. }) => true,
        Some(Part::Text { .. }) => true,
        _ => false,
    }
}

#[component]
pub fn PartView(session_id: String, part: Part, live: bool, show_reasoning: bool) -> Element {
    let _m = crate::perf::mark("draw: part");
    let app = use_app();
    match part {
        Part::Text { text } => {
            let html = markdown::to_html(&text);
            rsx! { div { class: if live { "a-text md streaming" } else { "a-text md" }, dir: "auto", dangerous_inner_html: "{html}" } }
        }
        Part::Reasoning { text, duration_ms } => {
            if !show_reasoning {
                return rsx! {};
            }
            rsx! { Reasoning { text, duration_ms, live } }
        }
        Part::Tool(t) => rsx! { ToolView { session_id: session_id.clone(), tool: t } },
        Part::Plan { entries } => rsx! { PlanCard { entries } },
        Part::Error { message } => {
            let m = message.to_lowercase();
            let needs_login = m.contains("logged in") || m.contains("/login") || m.contains("authenticat") || m.contains("api key");
            rsx! {
                div { class: "err-card",
                    "{message}"
                    if needs_login {
                        div { style: "margin-top: 8px;",
                            button { class: "ghost-btn",
                                onclick: move |_| {
                                    let s = app.peek_session(&session_id, |s| s.clone());
                                    if let Some(s) = s {
                                        let spec = s.agent.spec();
                                        let cwd = s.cwd().unwrap_or_else(|| ".".into());
                                        match spec.login_command {
                                            Some(cmd) => {
                                                let _ = crate::state::open_terminal(&cwd, cmd);
                                                app.toast(format!("Finish signing in to {} in the terminal, then retry", spec.name));
                                            }
                                            None => app.open_models(Some(s.agent.clone())),
                                        }
                                    }
                                },
                                Icon { i: I::Key, size: 12 }
                                "Sign in"
                            }
                        }
                    }
                }
            }
        }
        Part::Notice { text } => rsx! { div { class: "notice", "{text}" } },
        Part::File { path, .. } => rsx! {
            div { class: "tool-card", div { class: "tool-card-head", span { class: "ic", Icon { i: I::Paperclip, size: 13 } } span { class: "name", "{short_path(&path)}" } } }
        },
        Part::Image { .. } => {
            let src = crate::state::image_src(&part);
            let label = match &part {
                Part::Image { source: MediaSource::Path { path }, .. } => short_path(path),
                Part::Image { source: MediaSource::Url { url }, .. } => url.clone(),
                _ => "image".into(),
            };
            rsx! {
                if let Some(src) = src {
                    img { class: "a-img", src: "{src}", onclick: { let s2 = src.clone(); let mut a = app; move |_| a.ui.write().lightbox = Some(s2.clone()) } }
                } else {
                    div { class: "tool-card", div { class: "tool-card-head", span { class: "ic", Icon { i: I::Image, size: 13 } } span { class: "name", "{label}" } } }
                }
            }
        }
    }
}

#[component]
fn Reasoning(text: String, duration_ms: Option<u64>, live: bool) -> Element {
    let mut open = use_signal(|| false);
    let (verb, rest) = match duration_ms {
        Some(ms) if ms >= 1500 => ("Thought".to_string(), format!("{}s", (ms + 500) / 1000)),
        Some(_) => ("Thought".to_string(), "briefly".to_string()),
        None if live => ("Thinking".to_string(), String::new()),
        None => ("Thought".to_string(), String::new()),
    };
    let is_live = live && duration_ms.is_none();
    // Some models think without sharing it (Claude Code's own runs get the
    // thinking redacted): nothing to open.
    if text.trim().is_empty() {
        return rsx! {
            div {
                class: if is_live { "step running" } else { "step quiet" },
                title: if is_live { "" } else { "The model didn't share its reasoning for this step" },
                span { class: "verb", "{verb}" if is_live { {light(&verb)} } }
                if !rest.is_empty() { span { class: "target", "{rest}" } }
            }
        };
    }
    rsx! {
        div {
            class: if is_live { "step running" } else { "step" },
            onclick: move |_| open.toggle(),
            span { class: "verb", "{verb}" if is_live { {light(&verb)} } }
            if !rest.is_empty() { span { class: "target", "{rest}" } }
            span { class: "chev", if open() { Icon { i: I::ChevronDown, size: 12 } } else { Icon { i: I::ChevronRight, size: 12 } } }
        }
        if open() || is_live {
            div { class: "reasoning-text", "{text.trim()}" }
        }
    }
}

fn is_running(t: &ToolCall) -> bool {
    matches!(t.status, ToolStatus::Running | ToolStatus::Pending | ToolStatus::Approval)
}

fn verb_target(t: &ToolCall) -> (&'static str, String) {
    let running = is_running(t);
    let pick = |a: &'static str, b: &'static str| if running { a } else { b };
    let arg = |keys: &[&str]| keys.iter().find_map(|k| t.input.get(*k).and_then(|v| v.as_str())).map(|v| lary_core::lsf::first_line(v).to_string()).unwrap_or_default();
    // Tools named by what they do, whatever kind their name suggests.
    let named = match t.name.as_str() {
        "AskUserQuestion" | "ask_user" | "request_user_input" => Some((pick("Asking", "Asked"), question_text(t))),
        "ExitPlanMode" => Some((pick("Proposing plan", "Proposed plan"), String::new())),
        "EnterPlanMode" => Some(("Entered plan mode", String::new())),
        "Skill" => Some((pick("Using skill", "Used skill"), arg(&["skill", "name", "command"]))),
        "SlashCommand" => Some((pick("Running", "Ran"), arg(&["command"]))),
        // "select:A,B" names the tools loaded; anything else is a search.
        "ToolSearch" => Some((pick("Loading tools", "Loaded tools"), {
            let q = arg(&["query"]);
            q.strip_prefix("select:").map(|l| l.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")).unwrap_or(q)
        })),
        "SendMessage" => Some((pick("Messaging", "Messaged"), arg(&["to", "recipient"]))),
        // Codex giving one of its subagents more to do.
        "send_input" if t.input.get("description").is_some() => Some((pick("Messaging", "Messaged"), arg(&["description", "to"]))),
        "sleep" => Some((pick("Waiting", "Waited"), t.input.get("duration_ms").and_then(|d| d.as_u64()).map(|ms| format!("{}s", (ms + 500) / 1000)).unwrap_or_default())),
        "image_generation" => Some((pick("Generating image", "Generated image"), arg(&["prompt"]))),
        "SendUserFile" => Some((pick("Sending", "Sent"), t.input.get("files").and_then(|f| f.as_array()).map(|a| format!("{} file{}", a.len(), if a.len() == 1 { "" } else { "s" })).unwrap_or_default())),
        "PushNotification" => Some((pick("Notifying", "Notified"), arg(&["message"]))),
        "BashOutput" | "TaskOutput" | "AgentOutputTool" => Some((pick("Checking output", "Checked output"), arg(&["bash_id", "task_id", "shell_id", "agentId"]))),
        "KillShell" | "KillBash" | "TaskStop" => Some((pick("Stopping", "Stopped"), arg(&["shell_id", "task_id", "bash_id"]))),
        "Monitor" => Some((pick("Watching", "Watched"), arg(&["description", "command"]))),
        "ScheduleWakeup" => Some((pick("Scheduling", "Scheduled"), arg(&["reason"]))),
        "LSP" => Some((pick("Querying code", "Queried code"), arg(&["operation", "file_path"]))),
        "Workflow" => Some((pick("Running workflow", "Ran workflow"), arg(&["name", "description"]))),
        "ReadNotifications" => Some((pick("Reading notifications", "Read notifications"), String::new())),
        "TaskCreate" => Some((pick("Adding task", "Added task"), arg(&["subject", "title", "description"]))),
        "TaskUpdate" => Some((pick("Updating task", "Updated task"), arg(&["subject", "status", "taskId", "task_id"]))),
        "TaskList" | "TaskGet" => Some((pick("Checking tasks", "Checked tasks"), arg(&["taskId", "task_id"]))),
        "CronCreate" => Some((pick("Scheduling", "Scheduled"), arg(&["prompt", "description", "cron"]))),
        "CronDelete" => Some((pick("Unscheduling", "Unscheduled"), arg(&["id", "job_id"]))),
        "CronList" => Some((pick("Checking schedules", "Checked schedules"), String::new())),
        "TeamCreate" | "TeamDelete" => Some((pick("Updating team", "Updated team"), arg(&["name", "team_name"]))),
        "WebFetch" | "web_fetch" | "fetch" => Some((pick("Fetching", "Fetched"), arg(&["url"]))),
        "WebSearch" | "web_search" | "google_web_search" => Some((pick("Searching web", "Searched web"), arg(&["query"]))),
        "Glob" | "glob" | "find_files" => Some((pick("Listing", "Listed"), arg(&["pattern", "glob"]))),
        "Grep" | "grep" | "grep_search" | "ripgrep" | "search_file_content" => Some((pick("Grepping", "Grepped"), arg(&["pattern", "query", "regex"]))),
        "LS" | "ls" | "list_dir" | "list_directory" => Some((pick("Listing", "Listed"), arg(&["path", "relative_workspace_path", "dir_path"]))),
        "codebase_search" | "semantic_search" => Some((pick("Searching", "Searched"), arg(&["query"]))),
        _ => None,
    };
    if let Some(v) = named {
        return v;
    }
    if t.kind == ToolKind::Mcp {
        // mcp__server__tool → "server › tool" plus its main argument.
        let mut it = t.name.trim_start_matches("mcp__").trim_start_matches("mcp_").splitn(2, "__");
        let server = it.next().unwrap_or("").replace('_', " ");
        let tool = it.next().unwrap_or("").replace('_', " ");
        let main = generic_arg(t);
        let target = if tool.is_empty() { server } else { format!("{server} › {tool}") };
        return (pick("Calling", "Called"), if main.is_empty() { target } else { format!("{target} · {main}") });
    }
    let title = t.title.clone().unwrap_or_default();
    let rest = title.split_once(' ').map(|(_, r)| r.trim().to_string()).unwrap_or_default();
    let verb = match t.kind {
        ToolKind::Read => pick("Reading", "Read"),
        ToolKind::Edit => pick("Editing", "Edited"),
        ToolKind::Write => pick("Writing", "Wrote"),
        ToolKind::Delete => "Deleted",
        ToolKind::Move => "Moved",
        ToolKind::Search => pick("Searching", "Searched"),
        ToolKind::Shell => pick("Running", "Ran"),
        ToolKind::Fetch => pick("Fetching", "Fetched"),
        ToolKind::WebSearch => pick("Searching web", "Searched web"),
        ToolKind::Think => "Thought",
        ToolKind::Task => pick("Running subagent", "Subagent"),
        ToolKind::Todo => "Updated to-dos",
        ToolKind::Mcp | ToolKind::Other => pick("Running", "Used"),
    };
    let target = match t.kind {
        ToolKind::Other => {
            let main = generic_arg(t);
            let name = humanize_tool(&t.name);
            if main.is_empty() { name } else { format!("{name} · {main}") }
        }
        ToolKind::Todo | ToolKind::Think => String::new(),
        _ => rest,
    };
    (verb, target)
}

/// Lines a call changes (+, -): its diffs, or for a tool that writes (an
/// MCP tool that patches, updates or creates something) what its input adds
/// and takes away. Counted while the input is still being written.
fn line_change(t: &ToolCall) -> Option<(u32, u32)> {
    if !t.diffs.is_empty() {
        return Some(t.diffs.iter().fold((0, 0), |(a, r), d| (a + d.added, r + d.removed)));
    }
    if !matches!(t.kind, ToolKind::Mcp | ToolKind::Other | ToolKind::Edit | ToolKind::Write) {
        return None;
    }
    const WRITES: [&str; 15] = ["write", "edit", "patch", "update", "replace", "create", "insert", "modify", "save", "put", "apply", "set", "upsert", "append", "change"];
    let name = t.name.to_lowercase();
    let tool = name.rsplit("__").next().unwrap_or(&name);
    if !WRITES.iter().any(|w| tool.contains(w)) {
        return None;
    }
    let (mut add, mut del) = (0, 0);
    count_input(&t.input, false, &mut add, &mut del);
    (add + del > 0).then_some((add, del))
}

/// Add up what a write's input changes: old/new pairs and unified diffs at
/// any depth (a list of edits), and the text it writes (not in a list: a
/// plan's items have "content" too).
fn count_input(v: &serde_json::Value, in_list: bool, add: &mut u32, del: &mut u32) {
    const PAIRS: [(&str, &str); 9] = [
        ("old_string", "new_string"),
        ("old_str", "new_str"),
        ("oldtext", "newtext"),
        ("old_text", "new_text"),
        ("old", "new"),
        ("search", "replace"),
        ("find", "replace"),
        ("before", "after"),
        ("original", "updated"),
    ];
    const DIFFS: [&str; 3] = ["patch", "diff", "unified_diff"];
    const TEXTS: [&str; 14] = ["content", "contents", "new_content", "file_text", "code", "source", "html", "css", "js", "script", "style", "body", "template", "markup"];
    match v {
        serde_json::Value::Object(m) => {
            let get = |k: &str| m.iter().find(|(key, _)| key.to_lowercase() == k).and_then(|(_, v)| v.as_str());
            let mut used: Vec<String> = Vec::new();
            for (o, n) in PAIRS {
                if let (Some(old), Some(new)) = (get(o), get(n)) {
                    let (a, r) = delta(old, new);
                    *add += a;
                    *del += r;
                    used.extend([o.to_string(), n.to_string()]);
                }
            }
            for (k, val) in m {
                let key = k.to_lowercase();
                if used.contains(&key) {
                    continue;
                }
                match val {
                    serde_json::Value::String(s) if DIFFS.contains(&key.as_str()) && s.lines().any(|l| l.starts_with('+') || l.starts_with('-')) => {
                        for l in s.lines() {
                            if l.starts_with('+') && !l.starts_with("+++") {
                                *add += 1;
                            } else if l.starts_with('-') && !l.starts_with("---") {
                                *del += 1;
                            }
                        }
                    }
                    serde_json::Value::String(s) if !in_list && (TEXTS.contains(&key.as_str()) || DIFFS.contains(&key.as_str())) => *add += s.lines().count() as u32,
                    serde_json::Value::Object(_) | serde_json::Value::Array(_) => count_input(val, in_list, add, del),
                    _ => {}
                }
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| count_input(x, true, add, del)),
        _ => {}
    }
}

/// Added and removed lines from `old` to `new`; past a size where an exact
/// count would slow the redraws, every line counts.
fn delta(old: &str, new: &str) -> (u32, u32) {
    let (a, b) = (old.lines().count(), new.lines().count());
    if a * b > 250_000 {
        return (b as u32, a as u32);
    }
    lary_core::lsf::line_delta(old, new)
}

/// The argument that best describes a call to an unfamiliar tool.
fn generic_arg(t: &ToolCall) -> String {
    const KEYS: [&str; 14] = ["description", "command", "url", "query", "pattern", "file_path", "path", "name", "title", "prompt", "message", "text", "id", "repo"];
    KEYS.iter()
        .find_map(|k| t.input.get(*k).and_then(|v| v.as_str()).filter(|v| !v.trim().is_empty()))
        .map(|v| {
            let l = lary_core::lsf::first_line(v);
            if l.chars().count() > 80 { l.chars().take(77).collect::<String>() + "…" } else { l.to_string() }
        })
        .unwrap_or_default()
}

/// "ReadNotifications" → "Read notifications", "create_issue" → "Create issue".
fn humanize_tool(name: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in name.trim_start_matches("mcp__").chars() {
        if c == '_' || c == '-' {
            out.push(' ');
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        out.push(c);
    }
    let lower = out.to_lowercase();
    let mut ch = lower.chars();
    match ch.next() {
        Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
        None => String::new(),
    }
}

/// First question of an AskUserQuestion call.
fn question_text(t: &ToolCall) -> String {
    t.input
        .get("questions")
        .and_then(|q| q.as_array())
        .and_then(|a| a.first())
        .and_then(|q| q.get("question").and_then(|x| x.as_str()))
        .or_else(|| t.input.get("question").and_then(|x| x.as_str()))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The light that passes over a label while something is at work: two
/// soft windows sliding across a bright copy of its text (`.sh-w` in the
/// styles says why it's made this way). It goes inside the label, after
/// its text.
pub fn light(text: &str) -> Element {
    rsx! {
        span { class: "sh-w", aria_hidden: "true", span { class: "sh-t", "{text}" } }
        span { class: "sh-w b", aria_hidden: "true", span { class: "sh-t", "{text}" } }
    }
}

/// File (or folder) name a read / list call looked at.
fn read_target(t: &ToolCall) -> Option<String> {
    let path = ["file_path", "path", "target_file", "filePath", "notebook_path", "relative_workspace_path", "dir_path"]
        .iter()
        .find_map(|k| t.input.get(*k).and_then(|v| v.as_str()))
        .map(|s| s.to_string())
        .or_else(|| t.locations.first().cloned())?;
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    (!name.is_empty()).then(|| name.to_string())
}

#[component]
fn ExploreGroup(tools: Vec<ToolCall>) -> Element {
    let mut open = use_card_open(tools.first().map(|t| format!("x-{}", t.id)));
    let running = tools.iter().any(is_running);
    if tools.len() == 1 {
        return rsx! { Step { tool: tools[0].clone() } };
    }
    // "internet.rs, state.rs, 2 searches".
    let mut names: Vec<String> = Vec::new();
    let mut reads = 0;
    for t in tools.iter().filter(|t| t.kind == ToolKind::Read) {
        reads += 1;
        if let Some(n) = read_target(t) {
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    let searches = tools.len() - reads;
    let mut bits = Vec::new();
    match names.len() {
        0 if reads > 0 => bits.push(format!("{reads} file{}", if reads == 1 { "" } else { "s" })),
        0 => {}
        1..=3 => bits.push(names.join(", ")),
        n => bits.push(format!("{}, +{} files", names[..2].join(", "), n - 2)),
    }
    if searches > 0 {
        bits.push(format!("{searches} search{}", if searches == 1 { "" } else { "es" }));
    }
    let summary = bits.join(", ");
    rsx! {
        div { class: if running { "step running" } else { "step" }, onclick: move |_| open.toggle(),
            span { class: "verb", if running { "Exploring" {light("Exploring")} } else { "Explored" } }
            span { class: "target", "{summary}" }
            span { class: "chev", if open() { Icon { i: I::ChevronDown, size: 12 } } else { Icon { i: I::ChevronRight, size: 12 } } }
        }
        if open() {
            div { class: "sub-steps",
                for (i, t) in tools.into_iter().enumerate() {
                    Step { key: "{i}", tool: t }
                }
            }
        }
    }
}

/// A call that never ran: "Rejected" by the user, or "Stopped" with the turn.
fn skipped_label(tool: &ToolCall) -> Option<&'static str> {
    (tool.status == ToolStatus::Cancelled).then(|| {
        let out = tool.output.as_deref().unwrap_or("").to_ascii_lowercase();
        if out.contains("block") {
            "Blocked"
        } else if out.contains("reject") || out.contains("denied") || out.contains("declined") {
            "Rejected"
        } else {
            "Stopped"
        }
    })
}

/// What a call meant to do, for one that never ran ("Blocked edit a.rs").
fn intent(t: &ToolCall) -> &'static str {
    match t.kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Write => "write",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Shell => "run",
        ToolKind::Fetch => "fetch",
        ToolKind::WebSearch => "search the web for",
        _ => "use",
    }
}

/// A call that names background work by the agent's id for it (a message
/// to a subagent, stopping or reading a command): that work's own
/// description, from the call in `messages` that started it.
pub fn task_target(tool: &ToolCall, messages: &[lary_core::Message]) -> Option<String> {
    let keys: &[&str] = match tool.name.as_str() {
        "SendMessage" => &["to", "recipient"],
        "KillShell" | "KillBash" | "TaskStop" => &["task_id", "shell_id", "bash_id"],
        "BashOutput" | "TaskOutput" | "AgentOutputTool" => &["task_id", "bash_id", "shell_id", "agentId"],
        _ => return None,
    };
    let id = keys.iter().find_map(|k| tool.input.get(*k).and_then(|v| v.as_str()))?;
    lary_core::lsf::find_task(messages, id).and_then(|t| t.task_label())
}

/// A step in one line, as the transcript words it ("Messaged Echo test",
/// "Ran npm test"), for lists of steps elsewhere.
pub fn step_label(t: &ToolCall, messages: &[lary_core::Message]) -> String {
    let (verb, target) = verb_target(t);
    let target = task_target(t, messages).unwrap_or(target);
    let target = lary_core::lsf::first_line(&target).trim().to_string();
    if target.is_empty() {
        verb.to_string()
    } else {
        format!("{verb} {target}")
    }
}

#[component]
fn Step(tool: ToolCall) -> Element {
    let mut open = use_card_open(Some(tool.id.clone()));
    let app = use_app();
    let (verb, target) = verb_target(&tool);
    // The chat this step is in (its own transcript or a subagent's tab).
    let chat = try_consume_context::<CardKeep>().and_then(|k| k.0.split('/').next().map(String::from));
    let target = chat.and_then(|c| app.peek_session(&c, |s| task_target(&tool, &s.messages)).flatten()).unwrap_or(target);
    let failed = tool.is_error || tool.status == ToolStatus::Failed;
    let has_output = tool.output.as_ref().map(|o| !o.trim().is_empty()).unwrap_or(false);
    // MCP and unfamiliar tools also show what they were called with.
    let show_input = matches!(tool.kind, ToolKind::Mcp | ToolKind::Other) && tool.input.as_object().map(|o| !o.is_empty()).unwrap_or(false);
    let expandable = has_output || show_input;
    let output = clip(tool.output.clone().unwrap_or_default(), 12_000);
    let input = if show_input { clip(serde_json::to_string_pretty(&tool.input).unwrap_or_default(), 6_000) } else { String::new() };
    let dur = tool.duration_ms.filter(|d| *d >= 1000).map(|d| format!("{}s", (d + 500) / 1000));
    let skipped = skipped_label(&tool);
    // A call that never ran says so first ("Blocked edit a.rs"), not "Edited".
    // What it changes, counting up while the agent writes it (an animated
    // CSS property) and settling when the call ends.
    let change = if failed || skipped.is_some() { None } else { line_change(&tool) };
    let (verb, target) = match skipped {
        Some(label) => (label, format!("{} {target}", intent(&tool)).trim().to_string()),
        None => (verb, target),
    };
    rsx! {
        div {
            class: if is_running(&tool) { "step running" } else if failed { "step failed" } else if skipped.is_some() { "step skipped" } else { "step" },
            onclick: move |_| if expandable { open.toggle() },
            span { class: "verb", "{verb}" if is_running(&tool) { {light(verb)} } }
            span { class: "target", "{target}" }
            if let Some((a, r)) = change {
                span { class: "stats",
                    if a > 0 || r == 0 { span { class: "add cnt", style: "--n: {a};", "aria-label": "+{a}" } }
                    if r > 0 { span { class: "del cnt", style: "--n: {r};", "aria-label": "-{r}" } }
                }
            }
            if let Some(d) = dur { span { class: "dur", "{d}" } }
            if expandable {
                span { class: "chev", if open() { Icon { i: I::ChevronDown, size: 12 } } else { Icon { i: I::ChevronRight, size: 12 } } }
            }
        }
        ToolImages { images: tool.images.clone() }
        if open() {
            div { class: "tool-card tool-io",
                if show_input {
                    div { class: "io-label", "Input" }
                    pre { class: "io", "{input}" }
                }
                if has_output {
                    if show_input { div { class: "io-label", "Output" } }
                    pre { class: "io", "{output}" }
                }
            }
        }
    }
}

/// Images a tool returned, as thumbnails that open full size.
#[component]
fn ToolImages(images: Vec<Part>) -> Element {
    let mut app = use_app();
    let srcs: Vec<String> = images.iter().filter_map(crate::state::image_src).collect();
    if srcs.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "tool-images",
            for (i, src) in srcs.into_iter().enumerate() {
                img { key: "{i}", src: "{src}", onclick: move |e| { e.stop_propagation(); app.ui.write().lightbox = Some(src.clone()); } }
            }
        }
    }
}

/// The agent's to-do list (TodoWrite, update_plan, write_todos).
#[component]
fn TodoCard(tool: ToolCall) -> Element {
    // Claude {todos: [{content, status}]}, Codex {plan: [{step, status}]},
    // Droid {todos: "1. [completed] …"}.
    let Some(entries) = lary_formats::util::plan_from(&tool.input) else {
        return rsx! { Step { tool } };
    };
    rsx! { PlanCard { entries } }
}

#[component]
fn PlanCard(entries: Vec<PlanEntry>) -> Element {
    let done = entries.iter().filter(|e| e.status == PlanStatus::Completed).count();
    rsx! {
        div { class: "plan-card",
            div { class: "plan-head", "{entries.len()} To-dos · {done} done" }
            for (i, e) in entries.iter().enumerate() {
                div {
                    key: "{i}",
                    class: match e.status {
                        PlanStatus::Completed => "plan-entry completed",
                        PlanStatus::InProgress => "plan-entry in_progress",
                        _ => "plan-entry",
                    },
                    span { class: "box",
                        if e.status == PlanStatus::Completed { Icon { i: I::Check, size: 9, stroke: 3.0 } }
                    }
                    span { class: "txt", "{e.content}" }
                }
            }
        }
    }
}

/// A plan the agent proposed (ExitPlanMode).
#[component]
fn PlanProposal(session_id: String, tool: ToolCall) -> Element {
    // Waiting on it, the plan shows in the card above the input; once
    // decided, it stays here.
    if super::ask::waited_on(use_app(), &session_id, &tool.id) {
        return rsx! {};
    }
    let plan = tool.input.get("plan").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if plan.trim().is_empty() {
        return rsx! { Step { tool } };
    }
    let html = markdown::to_html(&plan);
    rsx! {
        div { class: "tool-card plan-proposal",
            div { class: "tool-card-head", span { class: "ic", Icon { i: I::List, size: 13 } } span { class: "name", "Plan" } }
            div { class: "a-text md", dangerous_inner_html: "{html}" }
        }
    }
}

#[component]
fn ToolView(session_id: String, tool: ToolCall) -> Element {
    if tool.kind == ToolKind::Task || !tool.subagent.is_empty() {
        return rsx! { super::tasks::SubagentCard { session_id, tool } };
    }
    match tool.name.as_str() {
        "ExitPlanMode" => return rsx! { PlanProposal { session_id, tool } },
        name if super::ask::QUESTION_TOOLS.contains(&name) => return rsx! { super::ask::AskCard { session_id, tool } },
        "BashOutput" | "TaskOutput" | "KillShell" | "KillBash" | "TaskStop" | "Monitor" => return rsx! { Step { tool } },
        _ => {}
    }
    if tool.kind == ToolKind::Todo {
        return rsx! { TodoCard { tool } };
    }
    if tool.kind.is_mutation() && !tool.diffs.is_empty() && !tool.is_error {
        return rsx! {
            for (i, d) in tool.diffs.iter().enumerate() {
                EditCard { key: "{i}", diff: d.clone(), running: is_running(&tool), live_id: format!("{}:{i}", tool.id) }
            }
        };
    }
    match tool.kind {
        ToolKind::Shell => rsx! { CommandCard { tool } },
        _ => rsx! { Step { tool } },
    }
}

/// Lines a preview shows while its edit is being written, once it's past a
/// few: the newest at the foot of a window of one height (the finished
/// card's), the older ones fading out at its top.
const TAIL_ROWS: usize = 6;

/// Lines a closed preview draws: the five in sight and a few under its fade.
const CLOSED_ROWS: usize = 8;

thread_local! {
    /// The most lines each live preview (a tool call's diff) has had: past a
    /// few, it's a window of one height until the edit is done, however its
    /// lines come and go (partial input can briefly give fewer, or none and
    /// the card is drawn again).
    static LIVE_PEAK: std::cell::RefCell<std::collections::HashMap<String, usize>> = Default::default();
}

/// `▤ file.rs +10 -9` card with a few changed lines previewed underneath.
#[component]
fn EditCard(diff: FileDiff, running: bool, live_id: String) -> Element {
    let mut app = use_app();
    let mut open = use_signal(|| false);
    let name = std::path::Path::new(&diff.path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or(diff.path.clone());
    // Its lines, worked out once for each version of the edit (not again
    // each time the card is drawn).
    let all = use_memo(use_reactive!(|diff| preview_lines(&diff)));
    let n_all = all.read().len();
    // While it is being written and past three lines, the newest lines in a
    // window that doesn't change size as they arrive.
    let tail = running
        && !open()
        && LIVE_PEAK.with(|m| {
            let mut m = m.borrow_mut();
            let peak = m.entry(live_id.clone()).or_insert(0);
            *peak = (*peak).max(n_all);
            *peak > 3
        });
    // Only the lines it shows are drawn: closed, the few in sight (a long
    // edit's hundreds wait until it's opened). Colored by the file's
    // language, the lines read as one piece so strings and comments that
    // span lines stay right; once for each version, open or closed.
    let name_c = name.clone();
    let shown = use_memo(use_reactive!(|tail, name_c| {
        let all = all.read();
        let lines: Vec<(&'static str, String)> = if tail {
            all[all.len().saturating_sub(TAIL_ROWS)..].to_vec()
        } else if open() {
            all.clone()
        } else {
            all.iter().take(CLOSED_ROWS).cloned().collect()
        };
        let code: String = lines.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n");
        let colored: Vec<Option<String>> = match crate::highlight::highlight_lines(&code, Some(&name_c)) {
            Some(h) if h.len() == lines.len() => h.into_iter().map(Some).collect(),
            _ => vec![None; lines.len()],
        };
        lines.into_iter().zip(colored).collect::<Vec<_>>()
    }));
    let lines = shown.read().clone();
    let path = diff.path.clone();
    rsx! {
        div { class: if running { "tool-card live" } else { "tool-card" },
            div { class: "tool-card-head", title: "{diff.path}", "data-path": "{diff.path}",
                onclick: move |_| {
                    let mut ui = app.ui.write();
                    ui.open_panel(RightTab::Changes, false);
                    ui.reveal_file = Some(path.clone());
                },
                span { class: "ic", if running { super::loaders::Orbit { size: 13 } } else { Icon { i: I::Lines, size: 13 } } }
                span { class: "name", "{name}" if running { {light(&name)} } }
                // The counts count up as lines arrive (an animated CSS property).
                span { class: "stats",
                    if diff.added > 0 || diff.removed == 0 { span { class: "add cnt", style: "--n: {diff.added};", "aria-label": "+{diff.added}" } }
                    if diff.removed > 0 { span { class: "del cnt", style: "--n: {diff.removed};", "aria-label": "-{diff.removed}" } }
                }
            }
            if n_all > 0 || tail {
                div { class: if open() { "preview open" } else if tail { "preview tail" } else { "preview" }, onclick: move |_| open.toggle(),
                    for (i, ((k, t), html)) in lines.into_iter().enumerate() {
                        if let Some(h) = html {
                            div { key: "{i}", class: "pv-line {k}", dangerous_inner_html: "{h}" }
                        } else {
                            div { key: "{i}", class: "pv-line {k}", "{t}" }
                        }
                    }
                }
            }
        }
    }
}

fn preview_lines(d: &FileDiff) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(u) = &d.unified {
        for l in u.lines() {
            if l.starts_with("@@") || l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") || l.starts_with("index ") {
                continue;
            }
            if let Some(t) = l.strip_prefix('+') {
                out.push(("add", t.to_string()));
            } else if let Some(t) = l.strip_prefix('-') {
                out.push(("del", t.to_string()));
            } else {
                out.push(("ctx", l.strip_prefix(' ').unwrap_or(l).to_string()));
            }
            if out.len() >= 400 {
                break;
            }
        }
        // Start the preview at the first change.
        if let Some(first) = out.iter().position(|(k, _)| *k != "ctx") {
            out.drain(..first.saturating_sub(1));
        }
        return out;
    }
    let old = d.old_text.as_deref().unwrap_or("");
    let new = d.new_text.as_deref().unwrap_or("");
    for (k, t) in line_ops(old, new, 1) {
        out.push((k, t));
        if out.len() >= 400 {
            break;
        }
    }
    out
}

/// Minimal line diff with `context` unchanged lines around each change.
pub fn line_ops(old: &str, new: &str, context: usize) -> Vec<(&'static str, String)> {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let mut out = Vec::new();
    for (gi, group) in diff.grouped_ops(context).iter().enumerate() {
        if gi > 0 {
            out.push(("ctx", "⋯".to_string()));
        }
        for op in group {
            for ch in diff.iter_changes(op) {
                let kind = match ch.tag() {
                    ChangeTag::Insert => "add",
                    ChangeTag::Delete => "del",
                    ChangeTag::Equal => "ctx",
                };
                out.push((kind, ch.value().trim_end_matches(['\n', '\r']).to_string()));
            }
        }
    }
    out
}

/// Shell command card: description first, the commands it ran muted.
#[component]
fn CommandCard(tool: ToolCall) -> Element {
    let mut open = use_card_open(Some(tool.id.clone()));
    let command = tool
        .input
        .get("command")
        .and_then(|c| c.as_str().map(|s| s.to_string()).or_else(|| c.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))))
        .or_else(|| tool.input.get("cmd").and_then(|c| c.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| tool.title.clone().unwrap_or_default().trim_start_matches("Ran ").to_string());
    let description = tool.input.get("description").and_then(|d| d.as_str()).map(|s| s.to_string());
    let programs = command_programs(&command);
    let running = is_running(&tool);
    let failed = tool.is_error || tool.status == ToolStatus::Failed;
    let skipped = skipped_label(&tool);
    let output = clip(tool.output.clone().unwrap_or_default(), 16_000);
    rsx! {
        div { class: "tool-card",
            div { class: "tool-card-head", onclick: move |_| open.toggle(),
                span { class: "ic",
                    if running { super::loaders::Orbit { size: 13 } }
                    else if failed { span { style: "color: var(--red)", Icon { i: I::Alert, size: 13 } } }
                    else { Icon { i: I::Terminal, size: 13 } }
                }
                match description {
                    Some(d) => rsx! {
                        span { class: if running { "desc shimmer" } else { "desc" }, "{d}" if running { {light(&d)} } }
                        span { class: "meta", "{programs}" }
                    },
                    None => rsx! { span { class: "desc mono", style: "font-size: var(--ui-xs);", "{lary_core::lsf::first_line(&command)}" } },
                }
                if let Some(label) = skipped { span { class: "skip-tag", "{label}" } }
            }
            if open() {
                div { class: "cmd", "$ {command}" }
                if !output.trim().is_empty() {
                    pre { "{output}" }
                }
            }
        }
        ToolImages { images: tool.images.clone() }
    }
}

/// "cd, git" from "cd repo && git log --oneline | head".
fn command_programs(cmd: &str) -> String {
    let mut progs: Vec<String> = Vec::new();
    for seg in cmd.split(['|', ';', '&', '\n']) {
        let w = seg.split_whitespace().find(|w| !w.contains('=')).unwrap_or("");
        let w = w.trim_matches(['(', ')', '"', '\'']);
        let base = w.rsplit(['/', '\\']).next().unwrap_or(w);
        if !base.is_empty() && !progs.iter().any(|p| p == base) {
            progs.push(base.to_string());
        }
    }
    if progs.len() > 3 {
        let extra = progs.len() - 2;
        progs.truncate(2);
        return format!("{}, {}+", progs.join(", "), extra);
    }
    progs.join(", ")
}

fn clip(s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let cut = s.char_indices().nth(max).map(|(i, _)| i).unwrap_or(s.len());
    format!("{}\n… ({} more bytes)", &s[..cut], s.len() - cut)
}

/// A count in short form, as everywhere in Lary ("950", "12.3K", "4.5M").
pub fn human_count(n: u64) -> String {
    super::usage::fmt_tokens(n)
}

#[cfg(test)]
mod tests {
    use lary_core::{ToolCall, ToolKind};
    use serde_json::json;

    /// A round draws its newest steps: the cut moves a block at a time,
    /// earlier ones come back when asked for, and nothing goes while the
    /// reader is inside the turn (up to a limit).
    #[test]
    fn a_round_draws_its_newest_steps() {
        use super::{hidden_steps, STEP_BLOCK, STEP_HELD_MAX, STEP_WINDOW};
        assert_eq!(hidden_steps(STEP_WINDOW, 0, None), 0);
        assert_eq!(hidden_steps(STEP_WINDOW + STEP_BLOCK - 1, 0, None), 0);
        assert_eq!(hidden_steps(STEP_WINDOW + STEP_BLOCK, 0, None), STEP_BLOCK);
        assert_eq!(hidden_steps(1000, 0, None), 1000 - STEP_WINDOW);
        // Asked for more: they show.
        assert_eq!(hidden_steps(1000, 240, None), 1000 - STEP_WINDOW - 240);
        assert_eq!(hidden_steps(100, 240, None), 0);
        // The reader is inside: the cut stays where it was...
        assert_eq!(hidden_steps(1000, 0, Some(400)), 400);
        // ...until the turn holds far more than they could be reading.
        assert_eq!(hidden_steps(5000, 0, Some(400)), 5000 - STEP_HELD_MAX);
        // It never moves back by itself either.
        assert_eq!(hidden_steps(300, 0, Some(400)), 220);
    }

    /// A long reply as drawn: only its newest parts are copied out, each
    /// knows where it sits in the whole reply (so it keeps its key as the
    /// cut moves), and an error among the earlier ones isn't lost.
    #[test]
    fn a_long_reply_is_drawn_from_its_tail() {
        use lary_core::{Message, Part, Role, Session};
        let mut s = Session::new(lary_core::AgentKind::ClaudeCode, None);
        s.messages.push(Message::new(Role::User, vec![Part::Text { text: "go".into() }]));
        let mut parts: Vec<Part> = (0..500).map(|i| Part::Text { text: format!("step {i}") }).collect();
        parts[3] = Part::Error { message: "early failure".into() };
        s.messages.push(Message::new(Role::Assistant, parts));
        let t = s.messages[0].created_at;
        let d = super::draw_turn(&s, 0, 2, t, t, true, false, &mut |_, total| super::hidden_steps(total, 0, None));
        assert_eq!(d.segs.len(), 1);
        let g = &d.segs[0];
        assert_eq!(g.hidden, 420);
        assert_eq!(g.replies.len(), 1);
        assert_eq!(g.replies[0].parts.len(), 80);
        assert_eq!(g.at, vec![(0, 420)]);
        assert!(matches!(&g.replies[0].parts[0], Part::Text { text } if text == "step 420"));
        assert_eq!(g.errors.len(), 1);
        // Everything, when asked for.
        let d = super::draw_turn(&s, 0, 2, t, t, true, false, &mut |_, _| 0);
        assert_eq!(d.segs[0].replies[0].parts.len(), 500);
        assert_eq!(d.segs[0].at, vec![(0, 0)]);
        assert!(d.segs[0].errors.is_empty());
    }

    /// What drawing a big chat's newest turn costs each time it's written
    /// to: `LARY_STRESS_SESSION=<file.lsf.jsonl> cargo test -- --ignored
    /// newest_turn_cost --nocapture`.
    #[test]
    #[ignore]
    fn newest_turn_cost() {
        let Ok(path) = std::env::var("LARY_STRESS_SESSION") else { return };
        let t0 = std::time::Instant::now();
        let s = lary_core::Session::from_jsonl(&std::fs::read_to_string(path).unwrap()).unwrap();
        println!("load {:?}, {} messages", t0.elapsed(), s.messages.len());
        let spans = super::turn_spans(&s.messages);
        let last = spans.last().unwrap();
        let msgs = &s.messages[last.start..last.end];
        let n = 20;
        let t1 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(super::turn_fp(msgs, None));
        }
        println!("fingerprint {:?} each", t1.elapsed() / n);
        // The turn as drawn (its newest steps), as each update draws it.
        let draw = || super::draw_turn(&s, last.start, last.end, msgs[0].created_at, s.updated_at, true, false, &mut |_, total| super::hidden_steps(total, 0, None));
        let t2 = std::time::Instant::now();
        let mut a = draw();
        for _ in 1..n {
            a = std::hint::black_box(draw());
        }
        let parts = |d: &super::Drawn| d.segs.iter().flat_map(|g| g.replies.iter()).map(|m| m.parts.len()).sum::<usize>();
        let all: usize = msgs.iter().map(|m| m.parts.len()).sum();
        println!("draw_turn {:?} each ({} rounds, {} of {} parts drawn)", t2.elapsed() / n, a.segs.len(), parts(&a), all);
        let b = draw();
        let t3 = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(a.segs.iter().zip(b.segs.iter()).all(|(x, y)| x.replies == y.replies));
        }
        println!("compare {:?} each", t3.elapsed() / n);
        let full: usize = msgs.iter().map(|m| serde_json::to_string(m).map(|x| x.len()).unwrap_or(0)).sum();
        let lite: usize = a.segs.iter().flat_map(|g| g.replies.iter()).map(|m| serde_json::to_string(m).map(|x| x.len()).unwrap_or(0)).sum();
        println!("turn {:.1} MB as stored, {:.2} MB as drawn", full as f64 / 1e6, lite as f64 / 1e6);
        // What one streamed update costs the transcript: the shown turns'
        // fingerprints, then the newest turn built and compared.
        let t4 = std::time::Instant::now();
        for _ in 0..n {
            for sp in spans.iter().rev().take(super::TURN_WINDOW) {
                std::hint::black_box(super::turn_fp(&s.messages[sp.start..sp.end], None));
            }
        }
        println!("update: fingerprints of shown turns {:?} each", t4.elapsed() / n);
        // What one save costs: the copy (on the window's thread), then the
        // text and the file (off it).
        let t5 = std::time::Instant::now();
        let copy = s.clone();
        let copied = t5.elapsed();
        let t6 = std::time::Instant::now();
        let text = copy.to_jsonl();
        println!("save: copy {:?}, to text {:?} ({:.1} MB)", copied, t6.elapsed(), text.len() as f64 / 1e6);
        let t7 = std::time::Instant::now();
        for _ in 0..5 {
            std::hint::black_box(s.summary());
        }
        println!("sidebar row (summary) {:?} each", t7.elapsed() / 5);
    }

    /// What a chat costs in memory: loaded, copied for a save, written, and
    /// as the transcript draws it. Run alone (`--ignored memory_cost`) with
    /// `LARY_STRESS_SESSION` naming an `.lsf.jsonl` file.
    #[test]
    #[ignore]
    fn memory_cost() {
        let Ok(path) = std::env::var("LARY_STRESS_SESSION") else { return };
        let mb = || crate::perf::private_bytes() as f64 / 1e6;
        let m0 = mb();
        let text = std::fs::read_to_string(&path).unwrap();
        let m1 = mb();
        let s = lary_core::Session::from_jsonl(&text).unwrap();
        let m2 = mb();
        drop(text);
        let m3 = mb();
        println!("file {:.0} MB; reading it +{:.0}; parsing +{:.0} (peak {:.0} over the start); the chat itself holds {:.0} MB", m1 - m0, m1 - m0, m2 - m1, m2 - m0, m3 - m0);
        let copy = s.clone();
        let m4 = mb();
        let out = copy.to_jsonl();
        let m5 = mb();
        drop(out);
        drop(copy);
        let m6 = mb();
        println!("a save: the copy +{:.0}, as text +{:.0}, kept after it's written +{:.0}", m4 - m3, m5 - m4, m6 - m3);
        let spans = super::turn_spans(&s.messages);
        let drawn: Vec<_> = spans
            .iter()
            .rev()
            .take(super::TURN_WINDOW)
            .map(|sp| super::draw_turn(&s, sp.start, sp.end, s.messages[sp.start].created_at, s.updated_at, false, false, &mut |_, total| super::hidden_steps(total, 0, None)))
            .collect();
        let m7 = mb();
        println!("the turns it draws ({}): +{:.0}", drawn.len(), m7 - m6);
        drop(drawn);
        drop(s);
        println!("after the chat is let go: {:.0} over the start", mb() - m0);
    }

    fn call(name: &str, kind: ToolKind, input: serde_json::Value) -> ToolCall {
        let mut t = ToolCall::new("t1", name, input);
        t.kind = kind;
        t
    }

    #[test]
    fn writes_count_their_lines() {
        // An MCP patch with find / replace pairs in a list.
        let patch = call("mcp__site-builder__patch", ToolKind::Mcp, json!({"id": 4242, "edits": [{"find": "a\nb", "replace": "a\nc\nd"}, {"find": "x", "replace": ""}]}));
        assert_eq!(super::line_change(&patch), Some((2, 2)));
        // One that writes a whole text.
        let create = call("mcp__docs__create_page", ToolKind::Mcp, json!({"title": "T", "content": "1\n2\n3"}));
        assert_eq!(super::line_change(&create), Some((3, 0)));
        // A unified diff.
        let diff = call("mcp__repo__apply_patch", ToolKind::Mcp, json!({"patch": "--- a\n+++ b\n@@\n-old\n+new\n+more"}));
        assert_eq!(super::line_change(&diff), Some((2, 1)));
        // Tools that only read change nothing.
        let read = call("mcp__docs__get_page", ToolKind::Mcp, json!({"content": "1\n2"}));
        assert_eq!(super::line_change(&read), None);
        let search = call("mcp__docs__search", ToolKind::Mcp, json!({"text": "x"}));
        assert_eq!(super::line_change(&search), None);
        // A plan's items aren't lines written.
        let plan = call("mcp__ccd_turn__update_plan", ToolKind::Mcp, json!({"items": [{"content": "Step one", "status": "pending"}]}));
        assert_eq!(super::line_change(&plan), None);
        // Fields of a record being updated are.
        let record = call("mcp__ide__update_record", ToolKind::Mcp, json!({"id": 7, "fields": {"html": "<p>a</p>\n<p>b</p>"}}));
        assert_eq!(super::line_change(&record), Some((2, 0)));
    }

    #[test]
    fn programs() {
        assert_eq!(super::command_programs("cd repo && git log --oneline | head -5"), "cd, git, head");
        assert_eq!(super::command_programs("ls -la"), "ls");
    }
}
