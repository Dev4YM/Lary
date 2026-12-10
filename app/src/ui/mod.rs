//! UI components.

mod appearance;
mod ask;
mod automations;
mod boot;
mod chat;
mod composer;
mod customize;
pub mod editor;
mod files;
pub mod harness_run;
mod home;
mod home_bg;
mod import_session;
pub mod loaders;
pub mod mentions;
mod meters;
pub mod menubar;
mod agent_models;
mod models;
mod overlays;
mod emoji;
pub mod projects;
mod profile;
mod request;
mod right;
mod settings;
pub mod setup;
mod sidebar;
mod tasks;
pub mod terminal;
mod transcript;
pub(crate) mod usage;

use dioxus::prelude::*;
use lary_core::AgentKind;

use crate::icons::{Icon, I};
use crate::state::{use_ui, App, SettingsTab, View};

pub use overlays::{ContextMenu, GlobalMenu, ModalHost, Palette, TabMenu, Toasts};

#[component]
pub fn Root() -> Element {
    let app = use_context_provider(App::new);
    use_hook(crate::platform::set_class_icon);
    // Lary's grain is ready before anything shows it (the model card's).
    use_hook(|| {
        document::eval(composer::GRAIN_JS);
    });

    crate::notify::track_window();
    crate::notify::use_tray(move || app.new_agent());

    // The side panel, one for every chat: as it was last time, and kept as
    // it changes (open or shut, its tabs).
    use_hook(move || {
        if let Some(p) = crate::keep::panel(crate::keep::WINDOW) {
            let mut app = app;
            p.apply(&mut app.ui.write());
        }
    });
    let panel = use_ui(|u| (u.right_open, u.right_tab, u.right_tabs.clone(), u.panel_full));
    use_effect(move || {
        let (open, tab, tabs, full) = panel();
        crate::keep::set_panel(crate::keep::WINDOW, crate::keep::Panel { open, tab, tabs, full });
    });
    // The new agent screen's picks, kept with its message.
    use_effect(move || crate::keep::set_draft(&app.draft.read()));
    // An account with a folder of its own added or removed: its sessions
    // come in (and are watched) at once.
    let homes = use_memo(move || crate::state::account_homes(&app.config.read()));
    let known = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(homes.peek().clone())));
    use_effect(move || {
        let h = homes();
        if *known.borrow() != h {
            *known.borrow_mut() = h.clone();
            lary_formats::set_account_homes(h);
            crate::live::restart(app);
            app.sync_imports(true);
        }
    });

    use_hook(move || {
        let stale = crate::notify::interrupted_sessions();
        if !stale.is_empty() {
            crate::notify::mark_interrupted(&stale);
            app.refresh_sessions();
            if app.config.read().settings.continue_interrupted {
                let mut a = app;
                a.ui.write().interrupted = stale;
            }
        }
        crate::highlight::warm_up();
        crate::spell::warm();
        crate::models_sync::start();
        crate::automations::start(app);
        app.detect_agents();
        crate::agent_models::start(app);
        // Agents' latest versions, for Settings → Agents to offer updates.
        crate::agent_versions::start();
        // After an update, say once what's new.
        {
            let last = app.config.peek().settings.last_version.clone();
            let now = crate::version::VERSION;
            if last.as_deref() != Some(now) {
                if last.as_deref().map(|prev| crate::version::newer(now, prev)).unwrap_or(false) && crate::version::notes(now).is_some() {
                    let mut a = app;
                    a.ui.write().modal = Some(crate::state::Modal::WhatsNew(now.to_string(), true));
                }
                app.update_config(|c| c.settings.last_version = Some(now.to_string()));
            }
        }
        // Companion mode brings every harness's sessions in.
        if app.config.read().settings.auto_import {
            app.sync_imports(true);
        }
        // Sessions other apps are writing update here as they change.
        crate::live::start(app);
        app.let_go_of_moved();
        // Plan limits stay current on their own.
        usage::keep_fresh(app);
        // Installed and portable copies look for a newer release when they
        // start, then every ten minutes. The clock decides when, so a
        // computer that slept looks as it wakes; a look that couldn't reach
        // GitHub is tried again in a few minutes. Turned on in Settings, it
        // looks at once.
        if !matches!(crate::install::current(), crate::install::Kind::Dev) {
            dioxus::core::spawn_forever(async move {
                use std::time::{Duration, SystemTime};
                // LARY_UPDATE_EVERY (seconds) shortens the wait for tests.
                let every = std::env::var("LARY_UPDATE_EVERY").ok().and_then(|v| v.parse::<u64>().ok()).filter(|s| *s >= 10).unwrap_or(600);
                tokio::time::sleep(Duration::from_secs(8)).await;
                let mut due = SystemTime::now();
                loop {
                    let s = app.config.peek().settings.clone();
                    if s.auto_update && s.updates != lary_core::UpdateMode::Off && SystemTime::now() >= due {
                        let asked = app.look_for_update(true).await;
                        due = SystemTime::now() + Duration::from_secs(if asked { every } else { every.min(300) });
                    }
                    tokio::time::sleep(Duration::from_secs(every.min(30))).await;
                }
            });
        }
        // Back where the window was when Lary closed.
        app.restore_layout();
        // Deleted chats past their days go for good (and archived ones past
        // theirs, when that's on): soon after start, then every few hours.
        dioxus::core::spawn_forever(async move {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            loop {
                app.sweep();
                tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
            }
        });
        // `lary-desktop --open <session-id>` opens a session directly.
        let args: Vec<String> = std::env::args().collect();
        if let Some(id) = args.iter().position(|a| a == "--open").and_then(|i| args.get(i + 1)) {
            app.open_session(id);
        }
        // `--prompt <text> [--agent <id>] [--cwd <dir>]` starts a new agent.
        let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
        if let Some(prompt) = arg("--prompt") {
            let mut app = app;
            if let Some(a) = arg("--agent") {
                app.draft.write().agent = lary_core::AgentKind::from_id(&a);
            }
            if let Some(dir) = arg("--cwd") {
                app.draft.write().workspace = Some(dir);
            }
            if let Some(m) = arg("--model") {
                app.draft.write().model = Some(m);
            }
            app.send(None, prompt, Vec::new());
        }
        match arg("--page").as_deref() {
            Some("automations") => app.navigate(View::Automations),
            Some("customize") => app.navigate(View::Customize),
            _ => {}
        }
        if let Some(tab) = args.iter().position(|a| a == "--settings").map(|i| args.get(i + 1).cloned().unwrap_or_default()) {
            let t = SettingsTab::ALL.into_iter().find(|t| t.label().to_lowercase().starts_with(&tab.to_lowercase())).unwrap_or(SettingsTab::General);
            app.open_settings(t);
        }
    });

    // The agents' browser tools reach Lary's browser tabs through here.
    use_hook(move || {
        crate::browser_host::set_app(app);
        crate::browser_control::start();
    });

    // Where the window is, the follow-ups waiting and each chat's browser
    // tabs are kept for the next launch as they change.
    let layout = use_memo(move || app.layout());
    use_effect(move || crate::keep::set_layout(&layout.read()));
    use_effect(move || crate::keep::set_queues(&app.queue.read()));
    // A prompt being edited is kept with its chat as it changes.
    use_effect(move || {
        let ed = app.editing.read();
        if let (Some(_), Some(chat)) = (&ed.msg, &ed.session) {
            crate::keep::set_value(chat, "edit", &Some(crate::state::EditState { confirm: None, ..ed.clone() }));
        }
    });
    use_effect(move || {
        let _ = crate::browser_host::STATE.read();
        crate::browser_host::keep();
    });

    // Bridge: system theme + global keyboard shortcuts from the webview.
    use_future(move || async move {
        // Tooltips name shortcuts the way macOS writes them (⌘K, not Ctrl+K).
        if cfg!(target_os = "macos") {
            document::eval(r#"window.__laryKeys = (s) => s.replace(/Ctrl\+/g, '⌘').replace(/Shift\+/g, '⇧').replace(/Alt\+/g, '⌥');"#);
        }
        // A row of tabs wider than its room scrolls sideways with the mouse
        // wheel too (a plain wheel only goes up and down).
        document::eval(
            r#"
            // An edge with more tabs past it fades (`more-left`, `more-right`):
            // a tab cut there reads as "more this way", not as cut off.
            if (!window.__laryTabEdges) {
              window.__laryTabEdges = true;
              const SEL = '.tab-row, .rp-tabs, .browser-tabs, .tab-strip';
              const edge = (r) => {
                r.classList.toggle('more-left', r.scrollLeft > 1);
                r.classList.toggle('more-right', r.scrollLeft + r.clientWidth < r.scrollWidth - 1);
              };
              let due = false;
              const all = () => { if (due) return; due = true; requestAnimationFrame(() => { due = false; document.querySelectorAll(SEL).forEach(edge); }); };
              document.addEventListener('scroll', (e) => { if (e.target.matches && e.target.matches(SEL)) edge(e.target); }, true);
              window.addEventListener('resize', all);
              // Only a change in a row of tabs (or a row coming) measures
              // them: an agent writing elsewhere doesn't.
              new MutationObserver((muts) => {
                for (const m of muts) {
                  if ((m.target.closest && m.target.closest(SEL)) || [...m.addedNodes].some((n) => n.nodeType === 1 && (n.matches(SEL) || n.querySelector(SEL)))) { all(); return; }
                }
              }).observe(document.body, { childList: true, subtree: true });
              all();
            }
            if (!window.__laryTabWheel) {
              window.__laryTabWheel = true;
              document.addEventListener('wheel', (e) => {
                // The nearest such row that overflows (merged, the chat's and
                // the panel's tabs scroll as one row).
                const ROWS = '.tab-row, .rp-tabs, .browser-tabs';
                let row = e.target.closest && e.target.closest(ROWS);
                while (row && row.scrollWidth <= row.clientWidth) row = row.parentElement && row.parentElement.closest(ROWS);
                if (!row || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return;
                row.scrollLeft += e.deltaY;
                e.preventDefault();
              }, { passive: false });
            }
            "#,
        );
        let mut ev = document::eval(
            r#"
            // Other scripts (each with its own channel) reach the app here.
            window.__larySend = (m) => dioxus.send(m);
            const mq = window.matchMedia('(prefers-color-scheme: dark)');
            dioxus.send({ t: 'theme', dark: mq.matches });
            mq.addEventListener('change', (e) => dioxus.send({ t: 'theme', dark: e.matches }));
            // Objects in text boxes (see mentions.rs): a token between two
            // invisible marks, drawn as a pill by a copy of the text behind
            // the box. One Backspace or Delete takes it whole, the cursor
            // never lands inside one, and copies leave the marks out.
            if (!window.__laryTok) {
              window.__laryTok = true;
              const O = '⁣', C = '⁤', MARKS = /[⁣⁤]/g;
              const isTok = (el) => !!el && el.tagName === 'TEXTAREA' && el.classList.contains('tok-input');
              const backOf = (el) => el.parentElement && el.parentElement.querySelector(':scope > .tok-back');
              const COPY = ['fontStyle','fontVariant','fontWeight','fontStretch','fontSize','lineHeight','fontFamily','fontKerning','fontFeatureSettings','letterSpacing','wordSpacing',
                'textAlign','textIndent','tabSize','direction','unicodeBidi','wordBreak','overflowWrap','paddingTop','paddingRight','paddingBottom','paddingLeft',
                'borderTopWidth','borderRightWidth','borderBottomWidth','borderLeftWidth'];
              // Lay the copy out exactly like the box (its width without a scrollbar).
              const sync = (el) => {
                const b = backOf(el);
                if (!b) return;
                const cs = getComputedStyle(el);
                for (const p of COPY) b.style[p] = cs[p];
                b.style.left = el.offsetLeft + 'px';
                b.style.top = el.offsetTop + 'px';
                b.style.width = (el.clientWidth + (parseFloat(cs.borderLeftWidth) || 0) + (parseFloat(cs.borderRightWidth) || 0)) + 'px';
                b.style.height = el.offsetHeight + 'px';
                b.scrollTop = el.scrollTop;
                b.scrollLeft = el.scrollLeft;
                b.dataset.synced = '1';
              };
              const later = (el) => requestAnimationFrame(() => sync(el));
              const ro = new ResizeObserver((es) => es.forEach(e => sync(e.target)));
              const init = (el) => {
                if (el.dataset.tok) return;
                el.dataset.tok = '1';
                ro.observe(el);
                const b = backOf(el);
                // The copy's text changes after the box's (when the app re-renders).
                if (b) new MutationObserver(() => sync(el)).observe(b, { childList: true, subtree: true, characterData: true });
                sync(el);
              };
              // Styled the moment it appears (before it's painted): a new box,
              // or a new copy behind one (an edit card opening).
              const scan = () => document.querySelectorAll('textarea.tok-input').forEach((el) => {
                if (!el.dataset.tok) init(el);
                const b = backOf(el);
                if (b && !b.dataset.synced) sync(el);
              });
              new MutationObserver(scan).observe(document.body, { childList: true, subtree: true });
              setInterval(scan, 700);
              document.addEventListener('focusin', (e) => { if (isTok(e.target)) { init(e.target); later(e.target); } });
              document.addEventListener('input', (e) => { if (isTok(e.target)) later(e.target); }, true);
              document.addEventListener('scroll', (e) => { if (isTok(e.target)) sync(e.target); }, true);
              // The object around position i, as [start, end), if i is inside one.
              const inside = (v, i) => {
                const o = v.lastIndexOf(O, i - 1);
                if (o < 0 || v.lastIndexOf(C, i - 1) > o) return null;
                const c = v.indexOf(C, o);
                return c >= i ? [o, c + 1] : null;
              };
              document.addEventListener('keydown', (e) => {
                const el = e.target;
                if (!isTok(el) || e.isComposing || (e.key !== 'Backspace' && e.key !== 'Delete')) return;
                const v = el.value, s = el.selectionStart, en = el.selectionEnd;
                let r = null;
                if (s !== en) {
                  const a = inside(v, s), b = inside(v, en);
                  if (a || b) r = [a ? a[0] : s, b ? b[1] : en];
                } else if (e.key === 'Backspace' && v[s - 1] === C) {
                  r = [v.lastIndexOf(O, s - 1), s];
                } else if (e.key === 'Delete' && v[s] === O) {
                  r = [s, v.indexOf(C, s) + 1];
                } else {
                  r = inside(v, s);
                }
                if (!r || r[0] < 0 || r[1] <= r[0]) return;
                e.preventDefault();
                // The space it was put in with goes too.
                if (v[r[1]] === ' ' && (r[0] === 0 || /\s/.test(v[r[0] - 1]))) r[1]++;
                el.setSelectionRange(r[0], r[1]);
                document.execCommand('delete');
              }, true);
              // The cursor steps over an object; a selection takes it whole.
              const lastAt = new WeakMap();
              document.addEventListener('selectionchange', () => {
                const el = document.activeElement;
                if (!isTok(el)) return;
                const v = el.value, s = el.selectionStart, en = el.selectionEnd;
                const prev = lastAt.has(el) ? lastAt.get(el) : s;
                if (v.indexOf(O) >= 0) {
                  if (s === en) {
                    const t = inside(v, s);
                    if (t) {
                      const to = prev <= t[0] ? t[1] : prev >= t[1] ? t[0] : (s - t[0] <= t[1] - s ? t[0] : t[1]);
                      el.setSelectionRange(to, to);
                    }
                  } else {
                    const a = inside(v, s), b = inside(v, en);
                    if (a || b) el.setSelectionRange(a ? a[0] : s, b ? b[1] : en, el.selectionDirection);
                  }
                }
                lastAt.set(el, el.selectionStart);
              });
              const marked = (el) => /[⁣⁤]/.test(el.value.slice(el.selectionStart, el.selectionEnd));
              for (const kind of ['copy', 'cut']) {
                document.addEventListener(kind, (e) => {
                  const el = document.activeElement;
                  if (!isTok(el) || !marked(el)) return;
                  e.preventDefault();
                  e.clipboardData.setData('text/plain', el.value.slice(el.selectionStart, el.selectionEnd).replace(MARKS, ''));
                  if (kind === 'cut') document.execCommand('delete');
                }, true);
              }
              document.addEventListener('paste', (e) => {
                const el = e.target;
                const t = e.clipboardData && e.clipboardData.getData('text/plain');
                if (!isTok(el) || !t || !MARKS.test(t)) return;
                MARKS.lastIndex = 0;
                e.preventDefault();
                document.execCommand('insertText', false, t.replace(MARKS, ''));
              }, true);
            }
            // The Browser tab's page area: where it is, and whether a menu or
            // dialog of the app's is over it (the page is a native view drawn
            // above the app, so it steps aside then). Sent when it changes.
            // A prompt pinned at the top while its turn scrolls by folds up
            // as the turn moves under it: its pictures go first, then its
            // lines, down to three, so it never leaves a gap or hides its
            // words behind a picture. Drawn only (clip and shift): nothing
            // in the chat moves.
            if (!window.__laryPins) {
              window.__laryPins = true;
              // The card's row also learns how much of it shows (what's
              // behind the card covers only that).
              const reset = (c) => { if (c.classList.contains('pinned')) { c.classList.remove('pinned', 'cut'); c.style.removeProperty('--pin-t'); c.style.removeProperty('--pin-vis'); c.style.removeProperty('--pin-cut'); c.style.removeProperty('--pin-pb'); if (c.parentElement) { c.parentElement.style.removeProperty('--pin-shown'); c.parentElement.classList.remove('folded'); } } };
              // Only the turns in sight are measured (a card pins inside its
              // own turn, and the page skips the ones out of sight: asking
              // where their parts are would make it lay them out), all of
              // them first and changed after: a change between two measures
              // makes the second lay the page out again.
              const pin = (sc) => {
                const view = sc.getBoundingClientRect();
                const seen = [], gone = [];
                for (const turn of sc.querySelectorAll(':scope > .transcript-inner > .turn')) {
                  const msg = turn.querySelector(':scope > .user-msg');
                  const card = msg && msg.querySelector(':scope > .user-card');
                  if (!card) continue;
                  const box = turn.getBoundingClientRect();
                  if (box.bottom < view.top - 60 || box.top > view.bottom + 60) { if (msg.classList.contains('floating') || card.classList.contains('pinned')) gone.push([msg, card]); continue; }
                  seen.push([turn, msg, card, box]);
                }
                const todo = seen.map(([turn, msg, card, box]) => {
                  const d = msg.getBoundingClientRect().top - (box.top + (parseFloat(getComputedStyle(turn).paddingTop) || 0));
                  if (d < 1 || card.classList.contains('expanded') || card.classList.contains('editing')) return [msg, card, d, null];
                  const full = card.offsetHeight;
                  const imgs = card.querySelector(':scope > .msg-images');
                  const imgH = imgs ? imgs.offsetHeight + (parseFloat(getComputedStyle(imgs).marginBottom) || 0) : 0;
                  const cs = getComputedStyle(card);
                  const lh = parseFloat(cs.lineHeight) || 22;
                  // Its padding and outline, around the lines.
                  const pad = (parseFloat(cs.paddingTop) || 0) + (parseFloat(cs.paddingBottom) || 0) + (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.borderBottomWidth) || 0);
                  const least = Math.min(full - imgH, Math.round(lh * 3 + pad));
                  const t = Math.round(Math.min(d, imgH));
                  let vis = Math.round(Math.max(least, full - d));
                  // Folded to whole lines: a normal box, its outline whole,
                  // not a line cut through or faded out at its foot.
                  // (Its pictures, if any, are out of sight by then.)
                  if (t === Math.round(imgH) && vis < full - t) {
                    const lines = Math.max(1, Math.floor((vis - pad + 1) / lh));
                    vis = Math.min(full - t, Math.round(lines * lh + pad));
                  }
                  const cut = Math.max(0, full - t - vis);
                  const pb = (parseFloat(cs.paddingBottom) || 0) + (parseFloat(cs.borderBottomWidth) || 0);
                  return [msg, card, d, (t === 0 && cut === 0) ? null : { t, vis, cut, pb }];
                });
                const set = (el, k, v) => { if (el.style.getPropertyValue(k) !== v) el.style.setProperty(k, v); };
                for (const [msg, card] of gone) { msg.classList.remove('floating'); reset(card); }
                for (const [msg, card, d, m] of todo) {
                  // Over its reply now: a light shadow says it floats there.
                  msg.classList.toggle('floating', d >= 1);
                  if (!m) { reset(card); continue; }
                  card.classList.add('pinned');
                  card.classList.toggle('cut', m.cut > 0);
                  // Folded: the box (its color, outline, shadow) is drawn by
                  // its row, as tall as it shows; the card's words end at the
                  // last whole line, so none of the next shows in its foot.
                  msg.classList.toggle('folded', m.cut > 0);
                  set(card, '--pin-t', m.t + 'px');
                  set(card, '--pin-vis', m.vis + 'px');
                  set(card, '--pin-cut', (m.cut > 0 ? m.cut + m.pb : 0) + 'px');
                  set(card, '--pin-pb', m.pb + 'px');
                  set(msg, '--pin-shown', m.vis + 'px');
                }
              };
              const due = new Set();
              const later = (sc) => {
                if (!due.size) requestAnimationFrame(() => { for (const s of due) pin(s); due.clear(); });
                due.add(sc);
              };
              document.addEventListener('scroll', (e) => { const sc = e.target; if (sc && sc.classList && sc.classList.contains('transcript')) later(sc); }, true);
              const all = () => document.querySelectorAll('.transcript').forEach(later);
              window.addEventListener('resize', all);
              document.addEventListener('click', () => setTimeout(all, 0), true);
            }
            if (!window.__laryBrowserArea) {
              window.__laryBrowserArea = true;
              // Dialogs over the whole window take the page's picture; the
              // rest (menus, dropdowns, tooltips, the model card and rail, the
              // unlock button) cut the page away where they are, so they
              // show at once and the page stays live around them.
              const COVER = '.modal, .palette, .lightbox, .overlay';
              const OVER = '.menu, .ctx-menu, #g-menu, .mp-card, .mp-rail, .mc-acct-pop, .l-tip.on, .lb-unlock';
              let last = '';
              const tick = () => {
                const a = document.getElementById('lb-area');
                let msg = { t: 'browser-area', none: true };
                if (a && a.isConnected && a.getClientRects().length) {
                  const r = a.getBoundingClientRect();
                  const d = window.devicePixelRatio || 1;
                  const over = (q) => q.width && q.height && q.right > r.left && q.left < r.right && q.bottom > r.top && q.top < r.bottom;
                  const seen = (o) => { const s = getComputedStyle(o); return s.visibility !== 'hidden' && s.display !== 'none' && parseFloat(s.opacity) > 0.02; };
                  let covered = false;
                  for (const o of document.querySelectorAll(COVER)) { if (over(o.getBoundingClientRect()) && seen(o)) { covered = true; break; } }
                  const holes = [];
                  if (!covered) for (const o of document.querySelectorAll(OVER)) {
                    const q = o.getBoundingClientRect();
                    if (!over(q) || !seen(o)) continue;
                    holes.push({ x: Math.floor(q.left * d), y: Math.floor(q.top * d), w: Math.ceil(q.width * d), h: Math.ceil(q.height * d), r: Math.round((parseFloat(getComputedStyle(o).borderTopLeftRadius) || 0) * d), u: o.classList.contains('lb-unlock') });
                  }
                  msg = { t: 'browser-area', x: Math.round(r.left * d), y: Math.round(r.top * d), w: Math.round(r.width * d), h: Math.round(r.height * d), covered, holes };
                }
                const k = JSON.stringify(msg);
                if (k !== last) { last = k; dioxus.send(msg); }
              };
              // The page's place is looked at often (60 times a second) only
              // while something may be moving it or coming over it: for a
              // moment after the pointer or the keys are used or the window
              // is sized, and for as long as each look finds a change (a
              // menu sliding in, the panel being dragged). The rest of the
              // time (a chat streaming beside a still page) ten looks a
              // second do. None of them asks the window for a frame: a look
              // on every frame kept the window busy for nothing.
              let soon = 0, quick = false, busyUntil = 0;
              const plan = (ms) => { clearTimeout(soon); quick = ms <= 16; soon = setTimeout(loop, ms); };
              const loop = () => {
                const was = last;
                tick();
                const now = performance.now();
                if (last !== was) busyUntil = now + 400;
                plan(!document.getElementById('lb-area') ? 250 : now < busyUntil ? 16 : 100);
              };
              const kick = () => { busyUntil = performance.now() + 400; if (!quick) plan(0); };
              for (const ev of ['pointerdown', 'pointerup', 'keydown', 'contextmenu', 'wheel']) window.addEventListener(ev, kick, { capture: true, passive: true });
              window.addEventListener('pointermove', (e) => { if (e.buttons) kick(); }, { capture: true, passive: true });
              window.addEventListener('resize', kick);
              new MutationObserver((muts) => {
                if (last.includes('"none"') && muts.some((m) => [...m.addedNodes].some((n) => n.nodeType === 1 && (n.id === 'lb-area' || n.querySelector('#lb-area'))))) kick();
              }).observe(document.body, { childList: true, subtree: true });
              kick();
            }
            // Copy buttons of code blocks (in rendered Markdown): the text
            // goes to the system clipboard through the app.
            if (!window.__laryCopy) {
              window.__laryCopy = true;
              document.addEventListener('click', (e) => {
                const b = e.target && e.target.closest ? e.target.closest('.code-copy') : null;
                if (!b) return;
                e.preventDefault();
                e.stopPropagation();
                const c = b.closest('.code-block');
                const code = c && c.querySelector('code');
                if (!code) return;
                dioxus.send({ t: 'copy', text: code.innerText.replace(/\n$/, '') });
                const u = b.querySelector('use');
                if (u) {
                  u.setAttribute('href', '#lucide-check');
                  b.classList.add('done');
                  clearTimeout(b.__t);
                  b.__t = setTimeout(() => { u.setAttribute('href', '#lucide-copy'); b.classList.remove('done'); }, 1400);
                }
              }, true);
            }
            // Links in an agent's words: a page opens in the browser, a file
            // or folder in the side panel (from its chat's folder).
            if (!window.__laryLinks) {
              window.__laryLinks = true;
              const go = (a) => {
                const chat = a.closest('[data-session]');
                if (a.dataset.path) dioxus.send({ t: 'open-link', path: a.dataset.path, session: chat ? chat.getAttribute('data-session') : null });
                else if (a.getAttribute('href')) dioxus.send({ t: 'open-link', url: a.getAttribute('href') });
              };
              document.addEventListener('click', (e) => {
                const a = e.target && e.target.closest ? e.target.closest('.md a.ln') : null;
                if (!a || e.button !== 0) return;
                e.preventDefault();
                e.stopPropagation();
                go(a);
              }, true);
              document.addEventListener('keydown', (e) => {
                if (e.key === 'Enter' && e.target && e.target.matches && e.target.matches('.md a.ln-file')) { e.preventDefault(); go(e.target); }
              }, true);
            }
            // Menus stay inside the window whatever loads into them after
            // they open: each open menu is re-fitted whenever its size
            // changes (more results, a longer list).
            if (!window.__laryMenus) {
              window.__laryMenus = true;
              const pad = 8;
              const minTop = () => { const b = document.querySelector('.menubar'); return (b ? b.getBoundingClientRect().bottom : 0) + pad; };
              const set = (m, k, v) => { if (m.style[k] !== v) m.style[k] = v; };
              const fit = (m) => {
                if (!m.isConnected) return;
                const r = m.getBoundingClientRect();
                if (!r.height) return;
                const top = minTop(), bottom = innerHeight - pad;
                const natural = m.scrollHeight;
                if (m.classList.contains('mention-menu')) {
                  // Visible room: the window under the menu bar, inside every
                  // box that scrolls or clips (New Agent's page scrolls under
                  // its drag strip).
                  let lo = top, hi = bottom;
                  for (let a = m.parentElement; a && a !== document.body; a = a.parentElement) {
                    const cs = getComputedStyle(a);
                    if (cs.overflowX === 'visible' && cs.overflowY === 'visible') continue;
                    const ar = a.getBoundingClientRect();
                    lo = Math.max(lo, ar.top + pad);
                    hi = Math.min(hi, ar.bottom - pad);
                  }
                  const wrap = m.parentElement.getBoundingClientRect();
                  const box = (m.parentElement.querySelector('.composer') || m.parentElement).getBoundingClientRect();
                  const above = box.top - 4 - lo, below = hi - (box.bottom + 4);
                  // Above the composer when the whole list fits there, else
                  // below when it fits there, else on the roomier side; the
                  // side it opened on stays while the list still fits it.
                  const want = Math.min(natural, 340);
                  const was = m.dataset.side;
                  const up = was === 'up' && above >= want ? true
                    : was === 'down' && below >= want ? false
                    : above >= want ? true : below >= want ? false : above >= below;
                  m.dataset.side = up ? 'up' : 'down';
                  const room = Math.max(48, Math.min(340, up ? above : below));
                  set(m, 'maxHeight', room + 'px');
                  if (up) { set(m, 'top', 'auto'); set(m, 'bottom', (wrap.bottom - box.top + 4) + 'px'); }
                  else { set(m, 'bottom', 'auto'); set(m, 'top', (box.bottom - wrap.top + 4) + 'px'); }
                  m.classList.toggle('flip-up', up);
                  // Across, it follows the @ or / it was opened from: its
                  // icons line up under that character (measured in a copy
                  // of the text laid out as the box lays it out), kept
                  // inside the composer.
                  const ta = m.parentElement.querySelector('textarea');
                  if (ta) {
                    const v = ta.value;
                    let i = ta.selectionStart;
                    // Back to where the token starts: its @ or /.
                    while (i > 0 && !/\s/.test(v[i - 1]) && v[i - 1] !== '⁤') i--;
                    const cs = getComputedStyle(ta);
                    const mir = window.__lMirror || (window.__lMirror = document.body.appendChild(document.createElement('div')));
                    for (const k of ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'letterSpacing', 'lineHeight', 'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth', 'borderLeftWidth', 'boxSizing', 'tabSize', 'textIndent', 'direction']) mir.style[k] = cs[k];
                    Object.assign(mir.style, { position: 'fixed', left: '-9999px', top: '0', visibility: 'hidden', whiteSpace: 'pre-wrap', overflowWrap: 'break-word', wordBreak: cs.wordBreak, width: ta.offsetWidth + 'px', borderStyle: 'solid' });
                    mir.textContent = v.slice(0, i);
                    const mark = mir.appendChild(document.createElement('span'));
                    mark.textContent = v.slice(i, i + 1) || '.';
                    const tr = ta.getBoundingClientRect();
                    const x = tr.left + mark.offsetLeft - ta.scrollLeft;
                    const w = m.offsetWidth;
                    const lo2 = box.left - wrap.left, hi2 = box.right - wrap.left - w;
                    set(m, 'left', Math.round(Math.max(lo2, Math.min(hi2, x - wrap.left - 12))) + 'px');
                  }
                  // Anything still drawn over its far edge (a header, a drag
                  // strip) takes that much off.
                  const r2 = m.getBoundingClientRect();
                  const y = up ? r2.top + 2 : r2.bottom - 2;
                  const hit = document.elementFromPoint(r2.left + 24, y);
                  if (hit && !m.contains(hit) && !hit.closest('.l-tip')) {
                    const hr = hit.getBoundingClientRect();
                    const lost = up ? hr.bottom - r2.top : r2.bottom - hr.top;
                    if (lost > 0 && lost < room) set(m, 'maxHeight', Math.max(48, room - lost - pad) + 'px');
                  }
                  return;
                }
                if (getComputedStyle(m).position !== 'fixed') return;
                const cap = parseFloat(getComputedStyle(m).getPropertyValue('--menu-max')) || 440;
                if (m.classList.contains('flip-up')) {
                  // Grows upward from where it was anchored, and shrinks back
                  // when its content does: measured at its own height. Its
                  // bottom is where it's anchored, not where its opening
                  // animation has it for now (4px lower: that cut its padding).
                  const anchored = parseFloat(m.style.bottom);
                  const end = m.style.bottom && m.style.bottom !== 'auto' && Number.isFinite(anchored) ? innerHeight - anchored : r.bottom;
                  const was = m.style.top;
                  m.style.top = 'auto';
                  const own = m.scrollHeight;
                  m.style.top = was;
                  const h = Math.min(own, cap, end - top);
                  set(m, 'maxHeight', Math.max(96, end - top) + 'px');
                  set(m, 'top', Math.max(top, end - h) + 'px');
                } else {
                  set(m, 'maxHeight', Math.max(96, Math.min(cap, bottom - r.top)) + 'px');
                  if (r.top < top) set(m, 'top', top + 'px');
                }
                if (r.right > innerWidth - pad) set(m, 'left', Math.max(pad, innerWidth - pad - r.width) + 'px');
              };
              const ro = new ResizeObserver((es) => { for (const e of es) fit(e.target); });
              const watch = (n) => {
                if (n.nodeType !== 1) return;
                const list = n.matches('.menu, .mention-menu') ? [n] : [...n.querySelectorAll('.menu, .mention-menu')];
                for (const m of list) { if (!m.__fitted) { m.__fitted = true; ro.observe(m); } requestAnimationFrame(() => fit(m)); }
              };
              new MutationObserver((ms) => { for (const mu of ms) { for (const n of mu.addedNodes) watch(n); if (mu.type === 'childList' && mu.target.closest) { const m = mu.target.closest('.menu, .mention-menu'); if (m) requestAnimationFrame(() => fit(m)); } } })
                .observe(document.body, { childList: true, subtree: true });
              window.addEventListener('resize', () => document.querySelectorAll('.menu, .mention-menu').forEach(fit));
            }
            // Fast typing: a field's text comes back from Lary after each
            // key, applied a frame later, so with quick keys an older text
            // lands on newer typing: it would eat characters and throw the
            // caret to the end (typing anywhere, not only at the end). Text
            // the user has already typed past isn't put back. Lary's own
            // changes, like clearing after sending or inserting an object,
            // still are: a field with data-gen bumps it with each of them.
            if (!window.__laryTypeGuard) {
              window.__laryTypeGuard = true;
              const guard = (el) => {
                if (el.__lguard) return;
                el.__lguard = true;
                const d = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value');
                if (!d || !d.set) return;
                const typed = [];
                const gen = () => el.getAttribute('data-gen');
                // The data-gen the user typed after: a newer one is Lary's change.
                let seen = gen();
                el.addEventListener('input', () => {
                  const now = performance.now();
                  typed.push({ v: d.get.call(el), t: now });
                  while (typed.length && now - typed[0].t > 2000) typed.shift();
                  seen = gen();
                }, true);
                const put = (v) => { seen = gen(); d.set.call(el, v); };
                Object.defineProperty(el, 'value', {
                  configurable: true,
                  get() { return d.get.call(el); },
                  set(v) {
                    v = String(v);
                    const cur = d.get.call(el);
                    const last = typed[typed.length - 1];
                    // An older text of the user's, while the field holds their latest.
                    const old = v !== cur && last && last.v === cur && typed.some((e) => e.v === v) && (v !== '' || gen() !== null);
                    if (!old || gen() !== seen) return put(v);
                    // Lary's change says so with data-gen, maybe later in this same update.
                    if (gen() !== null) queueMicrotask(() => { if (gen() !== seen) put(v); });
                  },
                });
              };
              document.addEventListener('focusin', (e) => {
                const el = e.target;
                if (el && (el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && (el.type === 'text' || el.type === 'search' || el.type === '')))) guard(el);
              }, true);
            }
            // Lary's own tooltips instead of the system's: a hovered
            // element's title moves to data-tip and shows in a small label.
            // The first one waits for the pointer to rest; moving on to a
            // neighbour right after shows the next at once. Rows (chats,
            // projects) wait longer and never chain, so running the pointer
            // down the sidebar doesn't flash a label on every row.
            if (!window.__laryTips) {
              window.__laryTips = true;
              const tip = document.createElement('div');
              tip.className = 'l-tip';
              tip.setAttribute('role', 'tooltip');
              document.body.appendChild(tip);
              const ROWS = '.chat-row, .repo-row, .agent-item, .nav-row';
              let target = null, timer = null, warm = 0;
              const hide = () => {
                clearTimeout(timer);
                timer = null;
                if (tip.classList.contains('on') && target && !target.matches(ROWS)) warm = performance.now() + 500;
                target = null;
                tip.classList.remove('on', 'warm');
              };
              const place = (el) => {
                const r = el.getBoundingClientRect();
                const t = tip.getBoundingClientRect();
                let x = Math.max(6, Math.min(r.left + r.width / 2 - t.width / 2, innerWidth - t.width - 6));
                let y = r.bottom + 4;
                // A browser page is a window over the app: a tip that would
                // land on it shows above its button instead.
                const page = document.getElementById('lb-area');
                const p = page && page.getBoundingClientRect();
                const onPage = p && p.width > 0 && x < p.right && x + t.width > p.left && y < p.bottom && y + t.height > p.top;
                if (y + t.height > innerHeight - 6 || onPage) y = r.top - t.height - 4;
                tip.style.left = x + 'px';
                tip.style.top = y + 'px';
              };
              // 'Search (Ctrl+K)': the shortcut is set apart, dimmer.
              const KEY = /^([\s\S]*?)\s*\(((?:Ctrl|Cmd|Shift|Alt|Option|Esc|Tab|Enter|F\d|⌘|⌃|⌥|⇧)[^()]*)\)([\s\S]*)$/;
              const fill = (text) => {
                const t = window.__laryKeys ? window.__laryKeys(text) : text;
                const m = KEY.exec(t);
                tip.textContent = m ? m[1] : t;
                if (!m) return;
                const k = document.createElement('span');
                k.className = 'k';
                k.textContent = m[2];
                tip.appendChild(k);
                if (m[3]) tip.appendChild(document.createTextNode(m[3]));
              };
              document.addEventListener('mouseover', (e) => {
                const el = e.target && e.target.closest ? e.target.closest('[title], [data-tip]') : null;
                if (!el) { if (target) hide(); return; }
                if (el.hasAttribute('title')) {
                  const t = el.getAttribute('title');
                  el.removeAttribute('title');
                  if (t) el.setAttribute('data-tip', t); else el.removeAttribute('data-tip');
                }
                if (el === target) return;
                hide();
                if (!el.getAttribute('data-tip')) return;
                target = el;
                const row = el.matches(ROWS);
                const chained = !row && performance.now() < warm;
                const show = () => {
                  if (target !== el || !el.isConnected) return;
                  // A menu is open: only what's in it gets a tooltip.
                  if (document.querySelector('.menu-backdrop') && !el.closest('.menu')) return;
                  const root = document.querySelector('.lary-root');
                  tip.classList.toggle('dark', !!root && root.getAttribute('data-theme') === 'dark');
                  tip.classList.toggle('still', !!root && root.classList.contains('no-motion'));
                  tip.classList.toggle('warm', chained);
                  fill(el.getAttribute('data-tip'));
                  tip.style.left = '0px';
                  tip.style.top = '0px';
                  place(el);
                  tip.classList.add('on');
                };
                if (chained) show(); else timer = setTimeout(show, row ? 900 : 500);
              }, true);
              document.addEventListener('mousedown', hide, true);
              document.addEventListener('contextmenu', hide, true);
              document.addEventListener('keydown', hide, true);
              document.addEventListener('scroll', hide, true);
              window.addEventListener('blur', hide);
            }
            window.addEventListener('keydown', (e) => {
              // Keys typed into a terminal belong to the terminal.
              if (e.target && e.target.closest && e.target.closest('.xterm')) return;
              const mod = e.ctrlKey || e.metaKey;
              const k = (e.key || '').toLowerCase();
              if (k === 'escape') {
                // The prompt editor handles its own Escape.
                if (!(e.target && e.target.closest && e.target.closest('.user-msg.editing'))) dioxus.send({ t: 'key', k: 'escape', shift: false });
                return;
              }
              if (e.altKey && (k === 'arrowleft' || k === 'arrowright')) { e.preventDefault(); dioxus.send({ t: 'nav', d: k === 'arrowleft' ? -1 : 1 }); return; }
              // F2: rename the chat shown, in place in the list (a chat row
              // with the focus handles its own), unless typing somewhere.
              if (k === 'f2' && !mod && !e.altKey) {
                const el = e.target && e.target.nodeType === 1 && e.target.closest ? e.target : null;
                const typing = el && el.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"]), .monaco-editor, .xterm');
                if (!typing && !(el && el.closest('.chat-row'))) {
                  e.preventDefault();
                  // The open chat's row in sight (a pinned chat has two).
                  const row = [...document.querySelectorAll('.chat-row.selected[data-drag-session]')].find((r) => r.getClientRects().length);
                  dioxus.send({ t: 'rename', id: row ? row.getAttribute('data-drag-session') : null, place: row ? row.getAttribute('data-place') : null });
                }
                return;
              }
              // Typing with nothing to type into (no field, no menu or dialog
              // open): the letters go to the message box, the chat's own in
              // a side-by-side view.
              if (!mod && !e.altKey && !e.isComposing && !e.defaultPrevented && (e.key || '').length === 1) {
                const el = e.target && e.target.nodeType === 1 && e.target.closest ? e.target : null;
                // The code editor takes keys without a text field of its own
                // (Monaco's EditContext), as a terminal does.
                const typable = el && el.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"]), .monaco-editor, .xterm');
                const pressed = e.key === ' ' && el && el.closest('button, a, summary, label, [role="button"], [role="checkbox"], [role="tab"]');
                const open = [...document.querySelectorAll('.menu, .menu-backdrop, .overlay, .palette, [role="dialog"]')].some(m => m.offsetParent || m.getClientRects().length);
                if (!typable && !pressed && !open) {
                  // The chat in focus's box (split into widgets: the one in
                  // focus, never a greyed one).
                  const act = document.querySelector('.pane.active');
                  const box = [act ? act.querySelector('.composer textarea.c-text') : document.getElementById('composer-input')].find(x => x && x.getClientRects().length && !x.disabled && !x.readOnly && !x.closest('.tool-on'));
                  // Focused now, the key's letter lands in it.
                  if (box) { box.focus(); const n = box.value.length; box.setSelectionRange(n, n); }
                }
              }
              if (!mod) return;
              // Ctrl+Shift+V in a message box: the clipboard as plain text,
              // never made an attachment however long.
              if (e.shiftKey && k === 'v' && e.target && e.target.closest && e.target.closest('.composer, .user-msg.editing')) {
                e.preventDefault();
                window.__laryCtx = null;
                dioxus.send({ t: 'paste-plain' });
                return;
              }
              // In the code editor its own keys win (comment, go to line,
              // select line, chords, quick fixes).
              if (e.target && e.target.closest && e.target.closest('.monaco-editor') && ['/','g','l','k','p','e','i','d','f','h'].includes(k)) return;
              if (['k','n','b','j',',','l','p','r','w','e','g','i','.','/','=','+','-','0','tab'].includes(k)) {
                e.preventDefault();
                dioxus.send({ t: 'key', k, shift: e.shiftKey, alt: e.altKey });
              }
            }, true);
            // An Add to chat button over text selected in an agent's reply:
            // the quote goes into the message box as an object. It stays
            // while the chats change around it: a scroll moves it with the
            // text, and text drawn again under it (the reply still coming)
            // is selected again. Only the user's own press or key ends it.
            (() => {
              let pop = null, text = '', holder = null, scroller = null, touched = false, raf = 0, mo = null;
              const hide = () => { if (pop) pop.style.display = 'none'; text = ''; holder = null; scroller = null; if (mo) { mo.disconnect(); mo = null; } };
              const elOf = (n) => n && (n.nodeType === 1 ? n : n.parentElement);
              const inAgent = (n) => { const el = elOf(n); return !!(el && el.closest && el.closest('.a-text') && !el.closest('.composer')); };
              const scrollerOf = (el) => {
                for (let n = el; n && n !== document.body; n = n.parentElement) {
                  const o = getComputedStyle(n).overflowY;
                  if ((o === 'auto' || o === 'scroll') && n.scrollHeight > n.clientHeight) return n;
                }
                return null;
              };
              const rect = () => {
                const sel = window.getSelection();
                if (!sel || sel.isCollapsed || !sel.rangeCount) return null;
                const r = sel.getRangeAt(0).getBoundingClientRect();
                return r && (r.width || r.height) ? r : null;
              };
              const place = (r) => {
                const w = pop.offsetWidth || 104, h = pop.offsetHeight || 28;
                const x = Math.max(8, Math.min(r.left + r.width / 2 - w / 2, window.innerWidth - w - 8));
                const y = r.top - h - 8 >= 8 ? r.top - h - 8 : r.bottom + 8;
                pop.style.left = x + 'px';
                pop.style.top = y + 'px';
                // Scrolled out of its chat: out of sight until it's back.
                const b = scroller ? scroller.getBoundingClientRect() : { top: 0, bottom: window.innerHeight };
                pop.style.visibility = r.bottom > b.top && r.top < b.bottom ? '' : 'hidden';
              };
              // The same words in `el` again (drawn afresh), selected.
              const reselect = (el, want) => {
                const key = want.replace(/\s+/g, '');
                if (!key) return false;
                const map = [];
                let flat = '';
                const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
                for (let n = walk.nextNode(); n; n = walk.nextNode()) {
                  const v = n.nodeValue;
                  for (let i = 0; i < v.length; i++) if (!/\s/.test(v[i])) { flat += v[i]; map.push([n, i]); }
                }
                const at = flat.indexOf(key);
                if (at < 0) return false;
                const a = map[at], z = map[at + key.length - 1];
                const range = document.createRange();
                range.setStart(a[0], a[1]);
                range.setEnd(z[0], z[1] + 1);
                const sel = window.getSelection();
                sel.removeAllRanges();
                sel.addRange(range);
                return true;
              };
              const show = () => {
                const sel = window.getSelection();
                if (!sel || sel.isCollapsed || !sel.rangeCount || !String(sel).trim()) return hide();
                if (!inAgent(sel.anchorNode) && !inAgent(sel.focusNode)) return hide();
                const r = rect();
                if (!r) return hide();
                if (!pop) {
                  pop = document.createElement('button');
                  pop.className = 'quote-pop';
                  pop.title = 'Add it to your message';
                  pop.innerHTML = '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><use href=#lucide-message-square-quote></use></svg><span>Add to chat</span>';
                  // Pressing it keeps the selection.
                  pop.addEventListener('mousedown', (e) => e.preventDefault());
                  pop.addEventListener('click', (e) => {
                    e.preventDefault();
                    const t = String(window.getSelection() || '').trim() || text;
                    if (t) dioxus.send({ t: 'quote', text: t });
                    hide();
                    window.getSelection()?.removeAllRanges();
                  });
                  document.body.appendChild(pop);
                }
                text = String(sel).trim();
                const a = elOf(sel.anchorNode).closest('.a-text'), f = elOf(sel.focusNode).closest('.a-text');
                holder = a && a === f ? a : null;
                scroller = scrollerOf(elOf(sel.getRangeAt(0).commonAncestorContainer));
                touched = false;
                // The reply drawn again under it (still being written): the
                // same words selected again.
                if (mo) mo.disconnect();
                mo = null;
                if (holder) {
                  mo = new MutationObserver(() => {
                    if (!text || touched || !holder || !holder.isConnected) return;
                    const s = window.getSelection();
                    if (s && !s.isCollapsed && String(s).trim()) return;
                    if (reselect(holder, text)) follow();
                  });
                  mo.observe(holder, { childList: true, subtree: true, characterData: true });
                }
                // It lives outside the app's root: the theme's colors and font
                // come along each time it shows.
                const root = document.querySelector('.lary-root');
                if (root) {
                  const cs = getComputedStyle(root);
                  for (const v of ['--card', '--card-2', '--menu-bg', '--fg', '--fg-2', '--border', '--hover']) pop.style.setProperty(v, cs.getPropertyValue(v));
                  pop.style.fontFamily = cs.fontFamily;
                }
                if (pop.style.display !== 'flex') pop.style.display = 'flex';
                place(r);
              };
              const follow = () => {
                if (!pop || pop.style.display === 'none') return;
                cancelAnimationFrame(raf);
                raf = requestAnimationFrame(() => { const r = rect(); if (r) place(r); });
              };
              document.addEventListener('mouseup', (e) => { if (pop && pop.contains(e.target)) return; setTimeout(show, 0); });
              document.addEventListener('keyup', (e) => { if (e.shiftKey || e.key === 'Shift') setTimeout(show, 0); });
              document.addEventListener('mousedown', (e) => { if (pop && pop.contains(e.target)) return; touched = true; hide(); });
              document.addEventListener('keydown', () => { touched = true; }, true);
              document.addEventListener('scroll', follow, true);
              window.addEventListener('resize', follow);
              document.addEventListener('selectionchange', () => {
                if (!pop || pop.style.display === 'none') return;
                const s = window.getSelection();
                if (s && !s.isCollapsed) { follow(); return; }
                if (touched) return hide();
                // Not the user: the text was drawn again under the selection.
                requestAnimationFrame(() => {
                  if (!text || touched) return;
                  if (holder && holder.isConnected && reselect(holder, text)) follow();
                });
              });
            })();
            // Split into widgets: a press on a greyed one focuses it and goes
            // no further (its header's buttons work at once); scrolling it
            // works as it is. The lines between widgets size them.
            if (!window.__laryPanes) {
              window.__laryPanes = true;
              document.addEventListener('mousedown', (e) => {
                const t = e.target; if (!t || !t.closest) return;
                const line = t.closest('.pane-line');
                if (line && e.button === 0) {
                  e.preventDefault();
                  // The line beside the side panel sizes it against the widgets.
                  const panel = line.classList.contains('panel-line');
                  const split = line.parentElement, across = panel || split.classList.contains('across');
                  const sa = line.previousElementSibling, sb = line.nextElementSibling;
                  const r = split.getBoundingClientRect();
                  let at = null;
                  document.body.classList.add(across ? 'sizing-x' : 'sizing-y');
                  const move = (ev) => {
                    const f = across ? (ev.clientX - r.left) / r.width : (ev.clientY - r.top) / r.height;
                    at = panel ? Math.min(0.85, Math.max(0.3, f)) : Math.min(0.85, Math.max(0.15, f));
                    sa.style.flex = at + ' 1 0'; sb.style.flex = (1 - at) + ' 1 0';
                  };
                  const up = () => {
                    removeEventListener('mousemove', move, true); removeEventListener('mouseup', up, true);
                    document.body.classList.remove('sizing-x', 'sizing-y');
                    if (at != null) dioxus.send({ t: 'pane-at', path: line.dataset.path || '', at });
                  };
                  addEventListener('mousemove', move, true); addEventListener('mouseup', up, true);
                  return;
                }
                // A widget not in focus: focused. A greyed chat's first press
                // does nothing else (its header's buttons work at once); an
                // empty widget's list clicks at once.
                const pane = t.closest('.pane');
                if (!pane || !pane.dataset.pane || pane.classList.contains('active')) return;
                dioxus.send({ t: 'pane-focus', id: pane.dataset.pane });
                if (pane.classList.contains('preview') && !t.closest('.pane-head')) { e.preventDefault(); e.stopPropagation(); }
              }, true);
            }
            // Paste images / files / long text into the composer.
            document.addEventListener('paste', (e) => {
              const t = e.target;
              if (!t || !t.closest) return;
              // Into the composer, or into a sent prompt being edited.
              const edit = !!t.closest('.user-msg.editing');
              if (!edit && !t.closest('.composer')) return;
              const cd = e.clipboardData; if (!cd) return;
              const files = [...cd.items].filter(i => i.kind === 'file').map(i => i.getAsFile()).filter(Boolean);
              if (files.length) {
                e.preventDefault();
                for (const f of files) {
                  if (f.size > 25 * 1024 * 1024) continue;
                  const r = new FileReader();
                  r.onload = () => dioxus.send({ t: 'paste-file', name: f.name || 'pasted', data: r.result, edit });
                  r.readAsDataURL(f);
                }
                return;
              }
              // Text goes in the box as text up to 900 lines (or 100,000
              // characters); only more than that becomes an attachment.
              const text = cd.getData('text/plain') || '';
              if (text.length > 100000 || text.split('\n').length > 900) {
                e.preventDefault();
                dioxus.send({ t: 'paste-text', text });
              }
            }, true);
            // Window width for the narrow layout.
            let sizeT = null;
            const sendSize = () => dioxus.send({ t: 'size', w: window.innerWidth });
            sendSize();
            window.addEventListener('resize', () => { clearTimeout(sizeT); sizeT = setTimeout(sendSize, 80); });
            // Mouse back / forward buttons.
            window.addEventListener('mouseup', (e) => {
              if (e.button === 3 || e.button === 4) { e.preventDefault(); dioxus.send({ t: 'nav', d: e.button === 3 ? -1 : 1 }); }
            });
            // Menus don't block the window. A press outside every open menu
            // closes them (each backdrop is its menu's close handler) and
            // goes on to what was pressed; a press on a menu's own button
            // only closes it, so it doesn't open again on the click.
            window.addEventListener('pointerdown', (e) => {
              const backs = document.querySelectorAll('.menu-backdrop, .mp-edit-backdrop');
              if (!backs.length) return;
              const t = e.target instanceof Element ? e.target : null;
              if (t && t.closest('.menu, .mp-edit')) return;
              // The window's own bar (dragging it, its buttons) isn't part
              // of the app: pressing there leaves menus as they are. Its
              // File, Edit, View and Help open menus of their own.
              if (t && (t.closest('.drag, .win-controls') || (t.closest('.menubar') && !t.closest('.mb-item')))) return;
              const anchor = t && t.closest('.menu-anchor');
              const own = (anchor && anchor.querySelector('.menu')) || (t && t.closest('.mb-item.open'));
              for (const b of backs) b.click();
              // A right-click outside only closes them: it's taken there,
              // so no right-click menu or other dropdown opens from it and
              // nothing under it reacts.
              if (e.button === 2) {
                e.preventDefault(); e.stopPropagation();
                const eat = (ev) => { ev.preventDefault(); ev.stopImmediatePropagation(); };
                for (const k of ['mousedown', 'mouseup', 'contextmenu']) window.addEventListener(k, eat, { capture: true, once: true });
                setTimeout(() => { for (const k of ['mousedown', 'mouseup', 'contextmenu']) window.removeEventListener(k, eat, { capture: true }); }, 800);
                return;
              }
              if (own) {
                const eat = (ev) => { ev.stopPropagation(); ev.preventDefault(); };
                window.addEventListener('click', eat, { capture: true, once: true });
                setTimeout(() => window.removeEventListener('click', eat, { capture: true }), 600);
              }
            }, true);
            // Lary's own right-click menu everywhere (never the browser's).
            window.addEventListener('contextmenu', (e) => {
              e.preventDefault();
              let t = e.target instanceof Element ? e.target : document.body;
              let later = false;
              if (t.closest('.menu')) return;
              if (t.closest('[data-ctx]')) return; // components with their own menu
              const ed = t.closest('input, textarea, [contenteditable="true"]');
              window.__laryCtx = ed || null;
              let sel = '';
              if (ed && typeof ed.selectionStart === 'number') sel = ed.value.substring(ed.selectionStart, ed.selectionEnd);
              else sel = String(window.getSelection() || '');
              const a = t.closest('a[href]');
              const pre = t.closest('pre');
              const pathEl = t.closest('[data-path]');
              // A word right-clicked (or selected) in a text box: the menu
              // offers its corrections, the word selected once it's known to
              // be misspelled (as Chrome does).
              let spell = null;
              const wordy = /^[\p{L}\p{M}'\u2019]{2,40}$/u;
              const checked = ed && typeof ed.selectionStart === 'number' && (ed.classList.contains('tok-input') || ed.spellcheck !== false);
              if (checked && wordy.test(sel)) {
                spell = { word: sel, start: ed.selectionStart, end: ed.selectionEnd, pick: false };
              } else if (checked && !sel) {
                // The word under the pointer (the caret, if the point is no text).
                let at = ed.selectionStart;
                const cp = document.caretPositionFromPoint ? document.caretPositionFromPoint(e.clientX, e.clientY) : null;
                if (cp && cp.offsetNode === ed) at = cp.offset;
                const v = ed.value, isW = (c) => /[\p{L}\p{M}'\u2019]/u.test(c || '');
                let a = at, b = at;
                while (a > 0 && isW(v[a - 1])) a--;
                while (b < v.length && isW(v[b])) b++;
                const w = v.slice(a, b).replace(/^['\u2019]+|['\u2019]+$/g, '');
                if (wordy.test(w)) { const s = v.indexOf(w, a); spell = { word: w, start: s, end: s + w.length, pick: true }; }
              }
              const msg = { t: 'ctx', x: e.clientX, y: e.clientY, editable: !!ed, selection: sel.slice(0, 200000),
                link: a ? a.href : null, code: pre ? pre.innerText.slice(0, 500000) : null,
                path: pathEl ? pathEl.getAttribute('data-path') : null, image: t.tagName === 'IMG' ? t.src : null, spell };
              if (later) setTimeout(() => dioxus.send(msg), 0); else dioxus.send(msg);
            }, true);
            // Drag a chat (sidebar row or tab) onto a drop target. Pointer
            // based, so it works alongside the webview's file drop handling.
            (() => {
              let st = null;
              document.addEventListener('dragstart', (e) => { if (e.target.closest && e.target.closest('[data-drag-session]')) e.preventDefault(); }, true);
              document.addEventListener('pointerdown', (e) => {
                if (e.button !== 0 || !(e.target instanceof Element)) return;
                const src = e.target.closest('[data-drag-session]');
                if (!src || !src.getAttribute('data-drag-session')) return;
                const btn = e.target.closest('button');
                if (btn && btn !== src && src.contains(btn)) return;
                st = { id: src.getAttribute('data-drag-session'), title: src.getAttribute('data-drag-title') || '', x0: e.clientX, y0: e.clientY, active: false, zone: null, ghost: null };
              }, true);
              // Where a drop at (x, y) lands. Over a chat window the pointer's
              // place decides: near a composer attaches as context, an edge
              // opens side by side, anywhere else opens it here.
              const inside = (b, x, y, mx, my) => x >= b.left - mx && x <= b.right + mx && y >= b.top - my && y <= b.bottom + my;
              const zoneAt = (x, y) => {
                const ov = [...document.querySelectorAll('.drop-overlay')].find(o => inside(o.getBoundingClientRect(), x, y, 0, 0));
                if (!ov) {
                  const under = document.elementFromPoint(x, y);
                  const z = under && under.closest('[data-drop]');
                  return z ? { el: z, zone: z.getAttribute('data-drop'), target: z.getAttribute('data-drop-target') || '' } : null;
                }
                const r = ov.getBoundingClientRect();
                const scope = ov.parentElement || document;
                const page = st && st.id.startsWith('page:');
                const comp = [...scope.querySelectorAll('.composer')].find(c => inside(c.getBoundingClientRect(), x, y, 28, 40)) || (page ? scope.querySelector('.composer') : null);
                if (page && !comp) return null;
                if (comp) {
                  const b = comp.getBoundingClientRect();
                  ov.style.setProperty('--cx', (b.left - r.left - 8) + 'px');
                  ov.style.setProperty('--cy', (b.top - r.top - 8) + 'px');
                  ov.style.setProperty('--cw', (b.width + 16) + 'px');
                  ov.style.setProperty('--ch', (b.height + 16) + 'px');
                  const col = comp.closest('[data-session]');
                  return { el: ov, zone: 'context', target: col ? col.getAttribute('data-session') : (ov.getAttribute('data-drop-target') || '') };
                }
                let zone = 'here';
                if (ov.classList.contains('can-split')) {
                  const edge = Math.min(Math.max(120, r.width * 0.26), r.width * 0.4);
                  if (x < r.left + edge) zone = 'split-left';
                  else if (x > r.right - edge) zone = 'split';
                }
                return { el: ov, zone, target: ov.getAttribute('data-drop-target') || '' };
              };
              const mark = (z) => {
                const prev = st.zone;
                if (prev && (!z || prev.el !== z.el)) {
                  prev.el.classList.remove('over');
                  prev.el.removeAttribute('data-zone');
                }
                if (z) {
                  z.el.classList.add('over');
                  z.el.setAttribute('data-zone', z.zone);
                }
                st.zone = z;
              };
              window.addEventListener('pointermove', (e) => {
                if (!st || window.__larySorting) return;
                if (!st.active) {
                  if (Math.hypot(e.clientX - st.x0, e.clientY - st.y0) < 6) return;
                  st.active = true;
                  const g = document.createElement('div');
                  g.className = 'drag-ghost'; g.textContent = st.title || 'Chat';
                  (document.querySelector('.app') || document.body).appendChild(g); st.ghost = g;
                  document.documentElement.classList.add('dragging-chat');
                  window.getSelection()?.removeAllRanges();
                  dioxus.send({ t: 'drag', id: st.id });
                }
                st.ghost.style.transform = 'translate(' + (e.clientX + 14) + 'px,' + (e.clientY + 12) + 'px)';
                mark(zoneAt(e.clientX, e.clientY));
              }, true);
              const end = (cancel) => {
                if (!st) return;
                const s = st; st = null;
                if (!s.active) return;
                s.ghost && s.ghost.remove();
                document.documentElement.classList.remove('dragging-chat');
                if (s.zone) { s.zone.el.classList.remove('over'); s.zone.el.removeAttribute('data-zone'); }
                const z = cancel ? null : s.zone;
                dioxus.send({ t: 'drop', id: s.id, zone: z ? z.zone : null, target: z ? z.target : '' });
                // Swallow the click that ends a drag.
                const swallow = (ev) => { ev.stopPropagation(); ev.preventDefault(); };
                window.addEventListener('click', swallow, { capture: true, once: true });
                setTimeout(() => window.removeEventListener('click', swallow, true), 60);
              };
              window.addEventListener('pointerup', () => end(false), true);
              window.addEventListener('pointercancel', () => end(true), true);
              window.addEventListener('blur', () => end(true));
              window.addEventListener('keydown', (e) => { if (e.key === 'Escape' && st && st.active) { e.stopPropagation(); end(true); } }, true);
            })();
            // Dragging to reorder (projects, tabs, queued messages): a list
            // is `data-sort="<kind>"` (with `data-sort-axis="x"` for a row),
            // its items `data-sort-key`; an item with a `data-sort-handle`
            // inside drags by that only. The item lifts out of its list,
            // drawn above everything (no list edge cuts it or its shadow),
            // and follows the pointer both ways; the others slide aside to
            // open the gap where it would land, and the drop settles it there.
            if (!window.__larySort) {
              window.__larySort = true;
              let sd = null;
              const NO = 'button, input, textarea, select, a[href], [contenteditable="true"], .menu, .x';
              const listOf = (el) => el.closest('[data-sort]');
              const itemsOf = (list) => [...list.querySelectorAll('[data-sort-key]')].filter((i) => listOf(i) === list && i.getClientRects().length);
              const scrollerOf = (el) => {
                for (let n = el; n && n !== document.body; n = n.parentElement) {
                  const s = getComputedStyle(n);
                  if (/(auto|scroll)/.test(s.overflowY + s.overflowX) && (n.scrollHeight > n.clientHeight || n.scrollWidth > n.clientWidth)) return n;
                }
                return null;
              };
              document.addEventListener('pointerdown', (e) => {
                if (e.button !== 0 || !(e.target instanceof Element)) return;
                const item = e.target.closest('[data-sort-key]');
                if (!item || !item.getAttribute('data-sort-key')) return;
                const list = listOf(item);
                if (!list) return;
                // Its own buttons and fields stay theirs.
                const no = e.target.closest(NO);
                if (no && no !== item && item.contains(no)) return;
                const handle = item.querySelector('[data-sort-handle]');
                if (handle && !e.target.closest('[data-sort-handle]')) return;
                sd = { item, list, x0: e.clientX, y0: e.clientY, active: false };
              }, true);
              const lift = (e) => {
                const { item, list } = sd;
                const axis = list.getAttribute('data-sort-axis') === 'x' ? 'x' : 'y';
                const items = itemsOf(list);
                const from = items.indexOf(item);
                if (from < 0 || items.length < 2) { sd = null; return false; }
                const sc = scrollerOf(list);
                const st0 = sc ? (axis === 'y' ? sc.scrollTop : sc.scrollLeft) : 0;
                const rects = items.map((i) => i.getBoundingClientRect());
                const start = (r) => (axis === 'y' ? r.top : r.left);
                const size = (r) => (axis === 'y' ? r.height : r.width);
                // What moving one place takes: the item and the space after it.
                const me = rects[from];
                const next = rects[from + 1], prev = rects[from - 1];
                const space = next ? start(next) - (start(me) + size(me)) : prev ? start(me) - (start(prev) + size(prev)) : 0;
                const step = size(me) + Math.max(0, space);
                // The lifted copy: in a layer of its own, the item's look.
                const g = item.cloneNode(true);
                g.removeAttribute('data-sort-key');
                g.querySelectorAll('[id]').forEach((n) => n.removeAttribute('id'));
                const cs = getComputedStyle(item);
                let bg = cs.backgroundColor;
                for (let n = item.parentElement; n && (!bg || bg === 'rgba(0, 0, 0, 0)' || bg === 'transparent'); n = n.parentElement) bg = getComputedStyle(n).backgroundColor;
                g.classList.add('sort-lifted');
                Object.assign(g.style, { position: 'fixed', left: me.left + 'px', top: me.top + 'px', width: me.width + 'px', height: me.height + 'px', margin: '0', boxSizing: 'border-box', background: bg, color: cs.color, font: cs.font, zIndex: '1000', pointerEvents: 'none' });
                (document.querySelector('.lary-root') || document.body).appendChild(g);
                item.classList.add('sort-hole');
                document.documentElement.classList.add('sorting');
                window.getSelection()?.removeAllRanges();
                window.__larySorting = true;
                Object.assign(sd, { active: true, axis, items, rects, from, to: from, step, ghost: g, sc, st0, start, size, gx: e.clientX - me.left, gy: e.clientY - me.top });
                for (const i of items) i.style.transition = 'transform 160ms var(--ease, ease)';
                return true;
              };
              // Where it would land: past each neighbour's middle, one place.
              const place = () => {
                const { axis, items, rects, from, ghost, sc, st0, start, size } = sd;
                const g = ghost.getBoundingClientRect();
                const scrolled = sc ? (axis === 'y' ? sc.scrollTop : sc.scrollLeft) - st0 : 0;
                const mid = (axis === 'y' ? g.top + g.height / 2 : g.left + g.width / 2) + scrolled;
                let to = from;
                for (let i = from - 1; i >= 0; i--) if (mid < start(rects[i]) + size(rects[i]) / 2) to = i; else break;
                for (let i = from + 1; i < items.length; i++) if (mid > start(rects[i]) + size(rects[i]) / 2) to = i; else break;
                if (to === sd.to) return;
                sd.to = to;
                const t = (d) => (d ? (axis === 'y' ? `translateY(${d}px)` : `translateX(${d}px)`) : '');
                items.forEach((it, i) => {
                  if (i === from) {
                    // The hole goes where it would land.
                    let d = 0;
                    if (to > from) for (let k = from + 1; k <= to; k++) d += size(rects[k]) + (start(rects[k]) - (start(rects[k - 1]) + size(rects[k - 1])));
                    if (to < from) for (let k = to; k < from; k++) d -= size(rects[k]) + (start(rects[k + 1]) - (start(rects[k]) + size(rects[k])));
                    it.style.transform = t(d);
                  } else if (from < to && i > from && i <= to) it.style.transform = t(-sd.step);
                  else if (to < from && i >= to && i < from) it.style.transform = t(sd.step);
                  else it.style.transform = '';
                });
              };
              // Near its scroller's edge, the list scrolls under it.
              const edge = (x, y) => {
                const { sc, axis } = sd;
                if (!sc) return;
                const r = sc.getBoundingClientRect();
                const p = axis === 'y' ? y : x, lo = axis === 'y' ? r.top : r.left, hi = axis === 'y' ? r.bottom : r.right;
                const v = p < lo + 36 ? -Math.ceil((lo + 36 - p) / 4) : p > hi - 36 ? Math.ceil((p - (hi - 36)) / 4) : 0;
                if (!v) { sd.auto = 0; return; }
                sd.auto = v;
                if (sd.rolling) return;
                sd.rolling = true;
                const roll = () => {
                  if (!sd || !sd.active || !sd.auto) { if (sd) sd.rolling = false; return; }
                  if (axis === 'y') sc.scrollTop += sd.auto; else sc.scrollLeft += sd.auto;
                  place();
                  requestAnimationFrame(roll);
                };
                requestAnimationFrame(roll);
              };
              window.addEventListener('pointermove', (e) => {
                if (!sd) return;
                if (!sd.active) {
                  if (Math.hypot(e.clientX - sd.x0, e.clientY - sd.y0) < 5) return;
                  if (!lift(e)) return;
                }
                // A tab dragged well off its row leaves it: it becomes a
                // chat (or page) dragged into the window.
                const out = sd.axis === 'x' && sd.item.getAttribute('data-drag-session') && Math.abs(e.clientY - sd.y0) > 48;
                if (out) { done(true, true); return; }
                sd.ghost.style.transform = `translate(${e.clientX - sd.gx - sd.rects[sd.from].left}px, ${e.clientY - sd.gy - sd.rects[sd.from].top}px)`;
                place();
                edge(e.clientX, e.clientY);
              }, true);
              const done = (cancel, handoff) => {
                if (!sd) return;
                const d = sd; sd = null;
                window.__larySorting = false;
                if (!d.active) return;
                document.documentElement.classList.remove('sorting');
                const { items, from, ghost, list } = d;
                const to = cancel ? from : d.to;
                const keys = items.map((i) => i.getAttribute('data-sort-key'));
                const order = keys.slice();
                order.splice(to, 0, order.splice(from, 1)[0]);
                const finish = () => {
                  ghost.remove();
                  for (const i of items) { i.style.transition = 'none'; i.style.transform = ''; }
                  d.item.classList.remove('sort-hole');
                  requestAnimationFrame(() => { for (const i of items) i.style.transition = ''; });
                };
                if (handoff) { finish(); return; }
                // Settle into the gap (or back), then the list takes the order.
                const hole = d.item.getBoundingClientRect();
                ghost.style.transition = 'transform 160ms var(--ease, ease)';
                ghost.style.transform = `translate(${hole.left - d.rects[from].left}px, ${hole.top - d.rects[from].top}px)`;
                if (cancel || to === from) {
                  for (const i of items) i.style.transform = '';
                  setTimeout(finish, 170);
                } else {
                  setTimeout(() => {
                    dioxus.send({ t: 'sort', kind: list.getAttribute('data-sort'), scope: list.getAttribute('data-sort-scope') || '', from, to, order });
                    // Once the list shows the new order, nothing moves.
                    let tries = 0;
                    const wait = () => {
                      const now = itemsOf(list).map((i) => i.getAttribute('data-sort-key')).filter((k) => k);
                      if (now.join('\u0001') !== order.join('\u0001') && tries++ < 40) { requestAnimationFrame(wait); return; }
                      finish();
                    };
                    requestAnimationFrame(wait);
                  }, 170);
                }
                const swallow = (ev) => { ev.stopPropagation(); ev.preventDefault(); };
                window.addEventListener('click', swallow, { capture: true, once: true });
                setTimeout(() => window.removeEventListener('click', swallow, true), 60);
              };
              window.addEventListener('pointerup', () => done(false), true);
              window.addEventListener('pointercancel', () => done(true), true);
              window.addEventListener('blur', () => done(true));
              window.addEventListener('keydown', (e) => { if (e.key === 'Escape' && sd && sd.active) { e.stopPropagation(); done(true); } }, true);
            }
            "#,
        );
        while let Ok(v) = ev.recv::<serde_json::Value>().await {
            handle_bridge(app, v);
        }
    });

    // Interface zoom follows the setting.
    let zoom_level = app.config.read().settings.zoom;
    use_effect(use_reactive!(|zoom_level| {
        dioxus::desktop::window().set_zoom_level(zoom_level.clamp(0.5, 2.0));
    }));

    let dark = use_ui(|u| u.dark)();
    let narrow = use_ui(|u| u.win_w < NARROW)();
    let sidebar_open = use_ui(|u| u.sidebar_open)();
    let lightbox = use_ui(|u| u.lightbox.clone())();
    let cfg = app.config.read();
    let st = &cfg.settings;
    let theme = if dark { "dark" } else { "light" };
    let mut style = format!("--sidebar-w: {}px; --chat-w: {}px; --tw: {}px; {}", st.sidebar_width, st.chat_width, st.transcript_width.clamp(560, 1600), text_size_vars(st));
    if !st.accent.trim().is_empty() {
        style.push_str(&format!(" --accent-c: {};", st.accent.trim()));
    }
    if let Some(f) = st.ui_font.as_ref().filter(|f| !f.trim().is_empty()) {
        style.push_str(&format!(" --font: '{}', system-ui, sans-serif;", f.trim().replace('\'', "")));
    }
    if let Some(f) = st.mono_font.as_ref().filter(|f| !f.trim().is_empty()) {
        style.push_str(&format!(" --mono: '{}', ui-monospace, monospace;", f.trim().replace('\'', "")));
    }
    for (k, v) in &st.custom_colors {
        if let Some(var) = k.strip_prefix(&format!("{theme}.")) {
            if !v.trim().is_empty() && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                style.push_str(&format!(" --{var}: {};", v.trim()));
            }
        }
    }
    let mut class = String::from("app");
    if st.density == lary_core::Density::Compact {
        class.push_str(" compact");
    }
    if st.sidebar_right {
        class.push_str(" sidebar-right");
    }
    if st.reduce_motion {
        class.push_str(" no-motion");
    }
    match st.button_corners {
        lary_core::ButtonCorners::Solid => class.push_str(" corners-solid"),
        lary_core::ButtonCorners::Rounded => class.push_str(" corners-rounded"),
        lary_core::ButtonCorners::Balanced => {}
    }
    if narrow {
        class.push_str(" narrow");
    }
    let code_themes = (st.code_theme_light.clone(), st.code_theme_dark.clone());
    drop(cfg);

    let in_settings = matches!(&*app.view.read(), View::Settings(_));
    if !sidebar_open && !in_settings {
        class.push_str(" side-closed");
    }
    // Not an inline `style`: Dioxus restores inline properties a new value
    // leaves out, so removed colors (the Lary preset, Reset) would stick.
    let root_css = format!(".app.lary-root[data-theme] {{ {style} }}");
    rsx! {
        div { class: "{class} lary-root", "data-theme": "{theme}",
            style { "{root_css}" }
            crate::icons::IconSprite {}
            CodeStyles { light: code_themes.0.clone(), dark: code_themes.1.clone() }
            menubar::MenuBar {}
            div { class: "app-body",
                if in_settings {
                    settings::SettingsNav {}
                }
                // Always mounted: it slides in and out, and keeps its scroll
                // and open groups while Settings is shown.
                sidebar::Sidebar { parked: in_settings }
                if narrow && sidebar_open && !in_settings {
                    div { class: "narrow-backdrop", onclick: move |_| { let mut a = app; a.ui.write().sidebar_open = false; } }
                }
                Main {}
                if !in_settings {
                    SideToggle {}
                }
            }
            Palette {}
            ModalHost {}
            ContextMenu {}
            TabMenu {}
            GlobalMenu {}
            sidebar::SideCard {}
            Toasts {}
            boot::Boot {}
            if let Some(src) = lightbox {
                div { class: "lightbox", onclick: move |_| { let mut a = app; a.ui.write().lightbox = None; },
                    img { src: "{src}" }
                }
            }
        }
    }
}

fn handle_bridge(mut app: App, v: serde_json::Value) {
    let _m = crate::perf::mark("window message");
    match v["t"].as_str() {
        Some("theme") => {
            app.ui.write().system_dark = v["dark"].as_bool().unwrap_or(false);
            app.apply_theme();
        }
        // F2: the chat shown, renamed in place in the list; when its row
        // isn't on screen (a folded project), in the Rename dialog.
        Some("rename") => match v["id"].as_str() {
            Some(id) => {
                let mut ui = app.ui.write();
                ui.renaming = Some(id.to_string());
                ui.renaming_place = Some(if v["place"].as_str() == Some("pin") { "pin" } else { "list" });
            }
            None => {
                if let Some(id) = app.current_id() {
                    app.ui.write().modal = Some(crate::state::Modal::Rename(id));
                }
            }
        },
        Some("key") => {
            let k = v["k"].as_str().unwrap_or("");
            let shift = v["shift"].as_bool().unwrap_or(false);
            match (k, shift) {
                ("escape", _) => {
                    let editing = app.editing.peek().clone();
                    let (menus, palette, modal) = {
                        let ui = app.ui.peek();
                        (ui.gctx.is_some() || ui.ctx.is_some() || ui.menubar.is_some() || ui.tab_ctx.is_some(), ui.palette_open, ui.modal.is_some())
                    };
                    if menus {
                        let mut ui = app.ui.write();
                        ui.gctx = None;
                        ui.ctx = None;
                        ui.menubar = None;
                        ui.tab_ctx = None;
                    } else if editing.msg.is_some() {
                        if editing.confirm.is_some() {
                            app.editing.write().confirm = None;
                        } else {
                            app.request_edit(None);
                        }
                    } else if palette {
                        app.ui.write().palette_open = false;
                    } else if modal {
                        app.ui.write().modal = None;
                    }
                }
                ("k", _) | ("p", true) => {
                    let mut ui = app.ui.write();
                    ui.palette_open = !ui.palette_open;
                    ui.palette_query.clear();
                }
                ("n", _) => app.new_agent(),
                ("b", false) => {
                    let mut ui = app.ui.write();
                    ui.sidebar_open = !ui.sidebar_open;
                }
                ("b", true) => open_tool(app, crate::state::RightTab::Browser),
                ("j", true) => {
                    let open = !app.ui.read().right_open;
                    app.ui.write().right_open = open;
                    app.update_config(|c| c.settings.right_panel_open = open);
                }
                ("j", false) => open_tool(app, crate::state::RightTab::Terminal),
                ("e", false) => open_tool(app, crate::state::RightTab::Changes),
                ("g", _) => open_tool(app, crate::state::RightTab::Files),
                ("=", _) | ("+", _) => zoom(app, 0.1),
                ("-", _) => zoom(app, -0.1),
                ("0", _) => zoom(app, 0.0),
                (",", _) => app.open_settings(SettingsTab::General),
                ("l", _) => app.ui.write().focus_composer += 1,
                ("w", false) => {
                    let v = app.view.read().clone();
                    if v.is_tab() {
                        app.close_tab(&v);
                    }
                }
                ("tab", back) => {
                    let tabs = app.window_tabs();
                    if !tabs.is_empty() {
                        let v = app.view.read().clone();
                        let i = tabs.iter().position(|t| t.view == v);
                        let n = tabs.len() as isize;
                        let next = match i {
                            Some(i) => (i as isize + if back { -1 } else { 1 }).rem_euclid(n) as usize,
                            None => 0,
                        };
                        app.navigate(tabs[next].view.clone());
                    }
                }
                ("i", true) => {
                    if app.companion() {
                        app.sync_imports(false)
                    } else {
                        app.open_import_session()
                    }
                }
                (".", _) => {
                    if let Some(id) = app.current_id() {
                        app.stop_reply(&id);
                    }
                }
                _ => {}
            }
        }
        Some("nav") => app.go(v["d"].as_i64().unwrap_or(0) as isize),
        // A benchmark holds the engine at a memory level (see `lean`).
        Some("lean") if crate::perf::on() => crate::lean::hold(v["low"].as_bool()),
        // A test sets a chat to another of its agent's accounts, as picking
        // it in the model card does.
        Some("switch-account") if crate::perf::on() => {
            if let (Some(id), Some(account)) = (v["id"].as_str(), v["account"].as_str()) {
                app.switch_account(id, account.to_string());
            }
        }
        // …and to another model, as picking it in the model picker does.
        Some("set-model") if crate::perf::on() => {
            if let Some(id) = v["id"].as_str() {
                app.set_session_model(id, v["model"].as_str().map(String::from));
            }
        }
        Some("browser-area") => {
            let area = (!v["none"].as_bool().unwrap_or(false)).then(|| crate::browser_host::Area {
                x: v["x"].as_f64().unwrap_or(0.0),
                y: v["y"].as_f64().unwrap_or(0.0),
                w: v["w"].as_f64().unwrap_or(0.0),
                h: v["h"].as_f64().unwrap_or(0.0),
            });
            let holes = v["holes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| crate::browser_host::Hole {
                    x: o["x"].as_f64().unwrap_or(0.0),
                    y: o["y"].as_f64().unwrap_or(0.0),
                    w: o["w"].as_f64().unwrap_or(0.0),
                    h: o["h"].as_f64().unwrap_or(0.0),
                    r: o["r"].as_f64().unwrap_or(0.0),
                    unlock: o["u"].as_bool().unwrap_or(false),
                })
                .collect();
            crate::browser_host::set_area(area, v["covered"].as_bool().unwrap_or(false), holes);
        }
        Some("drag") => app.drag.set(v["id"].as_str().map(|s| s.to_string())),
        // Projects dragged into a new order; ones not shown keep their place
        // after them.
        // A list dragged into a new order (see the sorting script).
        Some("sort") => {
            let (from, to) = (v["from"].as_u64().unwrap_or(0) as usize, v["to"].as_u64().unwrap_or(0) as usize);
            let order: Vec<String> = v["order"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(String::from)).collect()).unwrap_or_default();
            match v["kind"].as_str() {
                Some("projects") if !order.is_empty() => {
                    app.update_config(|c| {
                        let rest: Vec<String> = c.settings.project_order.iter().filter(|k| !order.contains(k)).cloned().collect();
                        c.settings.project_order = order.into_iter().chain(rest).collect();
                    });
                }
                Some("panel-tabs") => {
                    let mut ui = app.ui.write();
                    if from < ui.right_tabs.len() && to < ui.right_tabs.len() {
                        let t = ui.right_tabs.remove(from);
                        ui.right_tabs.insert(to, t);
                    }
                }
                Some("queue") => {
                    if let Some(sid) = v["scope"].as_str().filter(|s| !s.is_empty()) {
                        app.queue_move(sid, from, to);
                    }
                }
                Some("chat-tools") => {
                    if let Some(chat) = v["scope"].as_str().filter(|s| !s.is_empty()) {
                        right::update_chat_tools(chat, |t| {
                            if from < t.tabs.len() && to < t.tabs.len() {
                                let x = t.tabs.remove(from);
                                t.tabs.insert(to, x);
                            }
                        });
                    }
                }
                Some("browser-tabs") => {
                    let ids: Vec<u64> = order.iter().filter_map(|k| k.parse().ok()).collect();
                    crate::browser_host::reorder(&ids);
                }
                _ => {}
            }
        }
        Some("project-order") => {
            let shown: Vec<String> = v["order"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(String::from)).collect()).unwrap_or_default();
            if !shown.is_empty() {
                app.update_config(|c| {
                    let rest: Vec<String> = c.settings.project_order.iter().filter(|k| !shown.contains(k)).cloned().collect();
                    c.settings.project_order = shown.into_iter().chain(rest).collect();
                });
            }
        }
        Some("drop") => {
            app.drag.set(None);
            let id = v["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                return;
            }
            let target = v["target"].as_str().map(|s| s.to_string()).filter(|s| !s.is_empty());
            // A browser page tab (or the Browser itself: the page it shows)
            // goes to the chat's box as context.
            if let Some(tab) = id.strip_prefix("page:") {
                if v["zone"].as_str() == Some("context") {
                    crate::browser_host::to_chat(tab, target);
                }
                return;
            }
            match v["zone"].as_str() {
                Some("here") => app.open_session(&id),
                // Onto the tab bar: next to the open chat, never inside it.
                Some("split") | Some("tabstrip") => app.open_split(&id),
                Some("split-left") => app.open_split_left(&id),
                Some("context") => {
                    let short = id[id.len().saturating_sub(8)..].to_string();
                    app.ui.write().compose_inbox.push((target, format!("@agent:{short}")));
                }
                _ => {}
            }
        }
        Some("paste-file") => {
            let data = v["data"].as_str().unwrap_or("");
            let name = v["name"].as_str().unwrap_or("pasted");
            match crate::state::save_data_url(data, name) {
                Ok(part) if v["edit"].as_bool() == Some(true) && app.editing.peek().msg.is_some() => app.editing.write().attachments.push(part),
                Ok(part) => app.ui.write().attach_inbox.push(part),
                Err(e) => app.toast_err(format!("Could not attach: {e}")),
            }
        }
        // A code block's Copy button: through the system clipboard (the
        // webview's own clipboard API isn't allowed to write).
        // Where a chat was left scrolled, once its scrolling settles.
        Some("scroll-kept") => {
            if let Some(id) = v["id"].as_str().filter(|s| !s.is_empty()) {
                transcript::keep_scroll(id, &v["kept"]);
            }
        }
        Some("sub-scroll-kept") => {
            if let (Some(id), Some(key)) = (v["id"].as_str(), v["key"].as_str().filter(|k| k.starts_with("sub."))) {
                tasks::keep_sub_scroll(id, key, v["top"].as_f64());
            }
        }
        // A link in an agent's words: a page in the browser; a file or folder
        // (from its chat's folder) in the side panel's Files.
        Some("open-link") => {
            if let Some(url) = v["url"].as_str() {
                let l = url.to_ascii_lowercase();
                if l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:") {
                    let _ = open::that(url);
                }
                return;
            }
            let Some(path) = v["path"].as_str() else { return };
            let chat = v["session"].as_str().map(String::from).or_else(|| app.current_id());
            let cwd = chat.as_deref().and_then(|c| app.peek_session(c, |s| s.cwd()).flatten());
            let p = std::path::Path::new(path);
            let full = match &cwd {
                Some(c) if !p.is_absolute() => std::path::Path::new(c).join(p),
                _ => p.to_path_buf(),
            };
            if !full.exists() {
                app.toast_err(format!("{path} isn't there"));
                return;
            }
            let mut ui = app.ui.write();
            ui.reveal_file = Some(full.to_string_lossy().to_string());
            ui.open_panel(crate::state::RightTab::Files, false);
        }
        Some("copy") => {
            if let Some(t) = v["text"].as_str() {
                app.copy_text(t);
            }
        }
        Some("paste-text") => {
            let text = v["text"].as_str().unwrap_or("").to_string();
            let lines = text.lines().count();
            app.ui.write().attach_inbox.push(lary_core::Part::File {
                path: format!("Pasted text · {lines} lines"),
                mime: Some("text/plain".into()),
                text: Some(text),
            });
            // Said once a run: how to paste it as text instead.
            static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !TOLD.swap(true, std::sync::atomic::Ordering::Relaxed) {
                app.toast("Long text was attached as a file. Ctrl+Shift+V pastes it as text.");
            }
        }
        Some("paste-plain") => menubar::paste_into_focused(),
        // A greyed widget pressed: its chat in focus.
        Some("pane-focus") => {
            if let Some(id) = v["id"].as_str() {
                if id.starts_with("pick:") {
                    app.focus_pick(id);
                } else {
                    app.ui.write().pane_focus = None;
                    app.open_session(id);
                }
            }
        }
        // A line between widgets dragged: its split's new share.
        // The line beside the side panel: the widgets' share, kept.
        Some("pane-at") if v["path"].as_str() == Some("panel") => {
            let at = v["at"].as_f64().unwrap_or(0.62).clamp(0.3, 0.85);
            app.ui.write().panel_at = at;
            crate::keep::set_value(crate::keep::WINDOW, "panes.panel", &at);
        }
        Some("pane-at") => app.size_pane(v["path"].as_str().unwrap_or(""), v["at"].as_f64().unwrap_or(0.5)),
        // The Add to chat button over agent text: an object in the chat's box.
        Some("quote") => {
            if let (Some(t), Some(id)) = (v["text"].as_str(), app.current_id()) {
                app.ui.write().chip_inbox.push((Some(id), mentions::MentionChip::quote(t), None));
            }
        }
        Some("size") => {
            let w = v["w"].as_f64().unwrap_or(1400.0);
            let old = app.ui.peek().win_w;
            if (old - w).abs() < 0.5 {
                return;
            }
            let was_narrow = old < NARROW;
            let mut ui = app.ui.write();
            ui.win_w = w;
            // Entering the narrow layout closes the overlay sidebar; leaving
            // it brings the sidebar back as it was.
            if w < NARROW && !was_narrow {
                ui.sidebar_wide = Some(ui.sidebar_open);
                ui.sidebar_open = false;
            } else if w >= NARROW && was_narrow {
                if let Some(open) = ui.sidebar_wide.take() {
                    ui.sidebar_open = open;
                }
            }
        }
        Some("ctx") => {
            let s = |k: &str| v[k].as_str().map(|x| x.to_string()).filter(|x| !x.is_empty());
            let g = crate::state::GlobalCtx {
                x: v["x"].as_f64().unwrap_or(0.0),
                y: v["y"].as_f64().unwrap_or(0.0),
                editable: v["editable"].as_bool().unwrap_or(false),
                selection: s("selection").unwrap_or_default(),
                link: s("link"),
                code: s("code"),
                path: s("path"),
                image: s("image"),
                spell: None,
            };
            let word = v["spell"]["word"].as_str().map(|w| (w.to_string(), v["spell"]["start"].as_u64().unwrap_or(0) as usize, v["spell"]["end"].as_u64().unwrap_or(0) as usize));
            let pick = v["spell"]["pick"].as_bool().unwrap_or(false);
            {
                let mut ui = app.ui.write();
                ui.ctx = None;
                ui.menubar = None;
            }
            match word {
                // The checker answers in a moment; the menu opens with its answer.
                Some((w, start, end)) => {
                    spawn(async move {
                        let w2 = w.clone();
                        let found = tokio::task::spawn_blocking(move || crate::spell::suggest(&w2)).await.ok().flatten();
                        // A misspelled word right-clicked is selected, so it's
                        // clear what a correction replaces.
                        if pick && found.is_some() {
                            document::eval(&format!("const el = window.__laryCtx; if (el) el.setSelectionRange({start}, {end});"));
                        }
                        let mut g = g;
                        g.spell = found.map(|suggestions| crate::state::Misspelling { word: w, start, end, suggestions });
                        app.ui.write().gctx = Some(g);
                    });
                }
                None => app.ui.write().gctx = Some(g),
            }
        }
        _ => {}
    }
}

/// Syntax-highlight + code-block styles for the chosen code themes.
#[component]
fn CodeStyles(light: Option<String>, dark: Option<String>) -> Element {
    let css = use_memo(use_reactive!(|light, dark| {
        format!("{}\n{}", crate::highlight::css_for(light.as_deref(), dark.as_deref()), crate::markdown::CSS)
    }));
    rsx! { style { "{css}" } }
}

/// A number with − / + buttons. It can also be typed (Enter or leaving the
/// field applies it) or nudged with the arrow keys; it stays within
/// `min`..=`max`.
#[component]
pub fn Stepper(value: u32, min: u32, max: u32, #[props(default = 1)] step: u32, #[props(default = "px")] unit: &'static str, onchange: EventHandler<u32>) -> Element {
    let set = move |v: i64| onchange.call(v.clamp(min as i64, max as i64) as u32);
    let (v, s) = (value as i64, step as i64);
    rsx! {
        div { class: "stepper",
            button { class: "st-btn", disabled: value <= min, title: "Smaller", "aria-label": "Decrease",
                onclick: move |_| set(v - s),
                crate::icons::Lucide { name: "minus".to_string(), size: 13, stroke: 2.0 }
            }
            label { class: "st-val",
                input {
                    r#type: "text",
                    inputmode: "numeric",
                    value: "{value}",
                    onchange: move |e| {
                        if let Ok(n) = e.value().trim().trim_end_matches(unit).trim().parse::<i64>() {
                            set(n);
                        }
                    },
                    onkeydown: move |e| match e.key() {
                        Key::ArrowUp => { e.prevent_default(); set(v + s) }
                        Key::ArrowDown => { e.prevent_default(); set(v - s) }
                        _ => {}
                    },
                }
                if !unit.is_empty() { span { class: "st-unit", "{unit}" } }
            }
            button { class: "st-btn", disabled: value >= max, title: "Larger", "aria-label": "Increase",
                onclick: move |_| set(v + s),
                crate::icons::Lucide { name: "plus".to_string(), size: 13, stroke: 2.0 }
            }
        }
    }
}

/// Sidebar width that suits a window `win_w` CSS px wide (double-click on
/// its edge).
pub fn auto_sidebar_width(win_w: f64) -> u32 {
    (win_w * 0.2).round().clamp(240.0, 320.0) as u32
}

/// Chat column width beside the side panel that suits the window: a little
/// over half of what the sidebar leaves, so both stay usable.
pub fn auto_chat_width(win_w: f64, sidebar: Option<u32>) -> u32 {
    let room = win_w - sidebar.map(|w| w as f64).unwrap_or(0.0);
    (room * 0.54).round().clamp(420.0, (room - 360.0).max(420.0)).min(1000.0) as u32
}

/// Whether a press on a resize handle is the second of a double-click
/// (the drag overlay swallows the browser's own dblclick).
pub fn second_press(last: &mut Option<std::time::Instant>) -> bool {
    let now = std::time::Instant::now();
    let double = last.map(|t| now.duration_since(t) < std::time::Duration::from_millis(350)).unwrap_or(false);
    *last = if double { None } else { Some(now) };
    double
}

/// CSS variables for the text sizes (Settings → Appearance → Text).
pub fn text_size_vars(s: &lary_core::Settings) -> String {
    TypeScale::of(s).vars()
}

/// Every kind of text's size and line height, set from the one text size
/// and the density. Line heights are whole pixels, so rows, carets and the
/// text drawn behind text boxes line up exactly at every size.
#[derive(Debug, PartialEq)]
pub struct TypeScale {
    /// (CSS variable, px)
    pub vars: Vec<(&'static str, f64)>,
}

impl TypeScale {
    pub fn of(s: &lary_core::Settings) -> TypeScale {
        let b = s.text_size.px() as f64;
        let compact = s.density == lary_core::Density::Compact;
        let lh = |px: f64, ratio: f64, min: f64| (px * ratio).round().max(min);
        let (steps, code, note) = (b - 1.0, b - 2.0, b - 2.0);
        TypeScale {
            vars: vec![
                // The agent's replies; headings and inline code scale with them.
                ("fs", b),
                ("lh", lh(b, if compact { 1.5 } else { 1.7 }, 0.0)),
                // Your messages, and what you type.
                ("fs-prompt", b),
                ("lh-prompt", lh(b, if compact { 1.43 } else { 1.57 }, 0.0)),
                ("fs-composer", b),
                ("lh-composer", lh(b, 1.43, 0.0)),
                // Tool steps, and the heads of tool cards a size below them.
                // Steps get room to breathe: 13 px text on 20 px lines makes
                // 28 px rows.
                ("fs-steps", steps),
                ("lh-steps", lh(steps, if compact { 1.38 } else { 1.54 }, 16.0)),
                ("fs-tool", steps - 1.0),
                ("lh-tool", lh(steps - 1.0, 1.33, 16.0)),
                // Code blocks, tool output and diffs.
                ("fs-code", code),
                ("lh-code", lh(code, 1.6, 0.0)),
                ("fs-out", code - 1.0),
                ("lh-out", lh(code - 1.0, 1.55, 0.0)),
                ("fs-diff", code - 0.5),
                ("lh-diff", lh(code - 0.5, 1.65, 0.0)),
                // Thinking and other quiet text in the chat.
                ("fs-note", note),
                ("lh-note", lh(note, 1.55, 0.0)),
                // Sidebar rows (and their times), and the terminal.
                ("fs-side", b - 1.0),
                ("fs-side-2", b - 2.0),
                ("fs-term", b - 1.0),
            ],
        }
    }

    #[cfg(test)]
    pub fn get(&self, var: &str) -> f64 {
        self.vars.iter().find(|(k, _)| *k == var).map_or(0.0, |(_, v)| *v)
    }

    fn vars(&self) -> String {
        self.vars.iter().map(|(k, v)| format!("--{k}: {v}px;")).collect::<Vec<_>>().join(" ")
    }
}

/// A widget's state kept with its chat (a card left open, a group folded):
/// as it was when the chat is shown again, also after a restart. The widget
/// is one per chat (keyed by it), so its state is read once.
pub fn use_kept<T>(chat: &str, name: &'static str, default: impl FnOnce() -> T) -> Signal<T>
where
    T: Clone + PartialEq + serde::Serialize + serde::de::DeserializeOwned + 'static,
{
    let chat = use_hook(|| chat.to_string());
    let v = use_signal(|| crate::keep::value::<T>(&chat, name).unwrap_or_else(default));
    use_effect(move || {
        let now = v.read().clone();
        if !chat.is_empty() {
            crate::keep::set_value(&chat, name, &now);
        }
    });
    v
}

/// Below this window width the sidebar floats over the content.
pub const NARROW: f64 = 760.0;

/// Open the review pane on a tool tab (Changes, Browser, Terminal, Files).
pub fn open_tool(mut app: App, tab: crate::state::RightTab) {
    app.ui.write().open_panel(tab, false);
}

/// Ctrl + / Ctrl - / Ctrl 0 interface zoom (persisted in settings).
pub fn zoom(app: App, delta: f64) {
    let cur = app.config.read().settings.zoom;
    let z = if delta == 0.0 { 1.0 } else { ((cur + delta) * 10.0).round() / 10.0 };
    app.update_config(|c| c.settings.zoom = z.clamp(0.5, 2.0));
}

#[component]
fn Main() -> Element {
    let _m = crate::perf::mark("draw: main");
    let app = crate::state::use_app();
    let view = app.view.read().clone();
    // A session and its subagent tabs are one view: switching tabs swaps the
    // transcript and keeps the header and side panel as they are.
    let chat = match &view {
        View::Agent(id) => Some((id.clone(), None)),
        View::Subagent { session, tool } => Some((session.clone(), Some(tool.clone()))),
        _ => None,
    };
    let view_key = match &chat {
        Some((id, _)) if app.panes.read().as_ref().is_some_and(|p| p.count() > 1 && p.has(id)) => "panes".to_string(),
        Some((id, _)) => id.clone(),
        None => String::new(),
    };
    // A chat being opened: what's shown now greys while it loads.
    let opening = app.ui.read().opening.is_some();
    rsx! {
        div { class: if opening { "main opening" } else { "main" },
            if opening {
                div { class: "open-wait", "aria-label": "Opening the chat", span { class: "open-spin" } }
            }
            InterruptedBanner {}
            if let Some((id, sub)) = chat {
                // Split into widgets, the chats on screen stay as they are
                // while focus moves between them (one key for the split);
                // otherwise each chat is its own.
                chat::AgentView { key: "{view_key}", id, sub }
            } else {
                match view {
                    View::Home => rsx! { home::Home {} },
                    View::Settings(tab) => rsx! { settings::SettingsView { tab } },
                    View::Automations => rsx! { PageFrame { automations::AutomationsView {} } },
                    View::Customize => rsx! { PageFrame { customize::CustomizeView {} } },
                    View::Agent(_) | View::Subagent { .. } => rsx! {},
                }
            }
        }
    }
}

/// Offer to continue agents that were running when Lary closed.
#[component]
fn InterruptedBanner() -> Element {
    let mut app = crate::state::use_app();
    let ids = app.ui.read().interrupted.clone();
    if ids.is_empty() {
        return rsx! {};
    }
    let n = ids.len();
    let ids2 = ids.clone();
    rsx! {
        div { style: "display: flex; align-items: center; gap: 10px; margin: 8px 12px 0; padding: 8px 12px; border-radius: var(--r-lg); background: var(--amber-bg); color: var(--fg); font-size: var(--ui-sm); animation: rise-in var(--t-2) ease-out;",
            Icon { i: I::Alert, size: 14 }
            span { style: "flex: 1;", if n == 1 { "1 agent was interrupted when Lary closed." } else { "{n} agents were interrupted when Lary closed." } }
            if n == 1 {
                button { class: "ghost-btn", onclick: { let id = ids[0].clone(); move |_| app.open_session(&id) }, "Open" }
            }
            button { class: "primary-btn",
                onclick: move |_| {
                    for id in ids2.iter() {
                        app.send(Some(id.clone()), crate::notify::CONTINUE_PROMPT.to_string(), Vec::new());
                    }
                    app.ui.write().interrupted.clear();
                },
                if n == 1 { "Continue" } else { "Continue all" }
            }
            button { class: "icon-btn sm", title: "Dismiss", onclick: move |_| app.ui.write().interrupted.clear(), Icon { i: I::X, size: 12 } }
        }
    }
}

/// Header + scroll area for full pages (Automations, Customize).
#[component]
fn PageFrame(children: Element) -> Element {
    rsx! {
        div { class: "main-head",
            SidebarToggle {}
            div { class: "grow" }
        }
        div { style: "flex: 1; min-height: 0; overflow-y: auto;", {children} }
    }
}

// ------------------------------------------------------------------ shared bits

/// Minimize / maximize / close for the frameless window.
#[component]
pub fn WindowControls() -> Element {
    let mut app = crate::state::use_app();
    let window = dioxus::desktop::use_window();
    let maximized = app.ui.read().maximized;
    let w1 = window.clone();
    let w2 = window.clone();
    let w3 = window.clone();
    // macOS has its traffic lights and Linux the system's frame.
    if !crate::platform::DRAWS_CAPTION {
        return rsx! {};
    }
    rsx! {
        div { class: "win-controls",
            button { class: "win-btn", title: "Minimize", onclick: move |_| w1.set_minimized(true),
                Icon { i: I::Minimize, size: 14, stroke: 1.2 }
            }
            button { class: "win-btn", title: if maximized { "Restore" } else { "Maximize" },
                onclick: move |_| {
                    w2.toggle_maximized();
                    let m = w2.is_maximized();
                    app.ui.write().maximized = m;
                },
                if maximized {
                    Icon { i: I::Restore, size: 13, stroke: 1.2 }
                } else {
                    Icon { i: I::Maximize, size: 13, stroke: 1.2 }
                }
            }
            button { class: "win-btn close", title: "Close", onclick: move |_| { app.install_on_exit(); w3.close() },
                Icon { i: I::X, size: 15, stroke: 1.2 }
            }
        }
    }
}

/// Empty space in a header that drags the window; double-click maximizes
/// or restores (like a native title bar).
#[component]
pub fn DragRegion() -> Element {
    let mut app = crate::state::use_app();
    let window = dioxus::desktop::use_window();
    rsx! {
        div { class: "drag",
            onmousedown: move |e| {
                if e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) {
                    return;
                }
                // The native move loop eats the second click of a double
                // click, so time the presses here.
                use std::sync::Mutex;
                static LAST: Mutex<Option<(std::time::Instant, f64, f64)>> = Mutex::new(None);
                let p = e.screen_coordinates();
                let now = std::time::Instant::now();
                let double = {
                    let mut last = LAST.lock().unwrap();
                    let d = matches!(*last, Some((t, x, y)) if now.duration_since(t).as_millis() < 450 && (x - p.x).abs() < 6.0 && (y - p.y).abs() < 6.0);
                    *last = if d { None } else { Some((now, p.x, p.y)) };
                    d
                };
                if double {
                    window.toggle_maximized();
                    app.ui.write().maximized = window.is_maximized();
                } else {
                    window.drag();
                }
            },
        }
    }
}

/// Copy button that turns into a check for a moment — no toast.
#[component]
pub fn CopyButton(text: String, #[props(default = 14)] size: u32, #[props(default = "Copy")] title: &'static str) -> Element {
    let app = crate::state::use_app();
    let mut done = use_signal(|| false);
    rsx! {
        button { class: if done() { "icon-btn copied" } else { "icon-btn" }, title: if done() { "Copied" } else { title },
            onclick: move |e| {
                e.stop_propagation();
                app.copy_text(&text);
                done.set(true);
                spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1400)).await;
                    done.set(false);
                });
            },
            if done() { Icon { i: I::Check, size, stroke: 1.8 } } else { Icon { i: I::Copy, size, stroke: 1.5 } }
        }
    }
}

/// The sidebar's toggle: one button that stays where it is whether the
/// sidebar is open or not (headers leave room for it).
#[component]
fn SideToggle() -> Element {
    let mut app = crate::state::use_app();
    let open = app.ui.read().sidebar_open;
    let review = app
        .sessions
        .read()
        .iter()
        .filter(|s| !s.archived && s.unread && matches!(s.status, lary_core::SessionStatus::Review | lary_core::SessionStatus::Done))
        .count();
    rsx! {
        button { class: if open { "icon-btn pane-toggle side on" } else { "icon-btn pane-toggle side" },
            title: if open { "Hide sidebar (Ctrl+B)" } else { "Show sidebar (Ctrl+B)" },
            onclick: move |_| { let o = !app.ui.read().sidebar_open; app.ui.write().sidebar_open = o; },
            Icon { i: I::PanelLeft, size: 16, stroke: 1.5 }
            if !open && review > 0 {
                span { class: "badge", "{review}" }
            }
        }
    }
}

/// Search, in pane headers while the sidebar (which has its own) is hidden.
#[component]
pub fn SidebarToggle() -> Element {
    let mut app = crate::state::use_app();
    let open = app.ui.read().sidebar_open;
    let review = app
        .sessions
        .read()
        .iter()
        .filter(|s| !s.archived && s.unread && matches!(s.status, lary_core::SessionStatus::Review | lary_core::SessionStatus::Done))
        .count();
    let _ = review;
    if open {
        return rsx! {};
    }
    rsx! {
        button { class: "icon-btn", title: "Search (Ctrl+K)",
            onclick: move |_| {
                let mut ui = app.ui.write();
                ui.palette_open = true;
                ui.palette_query.clear();
            },
            Icon { i: I::Search, size: 15, stroke: 1.5 }
        }
    }
}

/// Agent brand glyph tinted with the brand color (falls back to the text
/// color when the brand color would vanish on the current theme).
#[component]
pub fn AgentGlyph(kind: AgentKind, #[props(default = "")] class: &'static str) -> Element {
    let app = crate::state::use_app();
    let spec = kind.spec();
    let glyph = match &kind {
        AgentKind::Custom(id) => id.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or("◆".into()),
        _ => spec.glyph.to_string(),
    };
    let color = glyph_color(spec.color, app.ui.read().dark);
    let size = match class {
        "lg" => 22,
        "md" => 18,
        _ => 14,
    };
    if let Some(svg) = crate::logos::agent_logo(&kind) {
        return rsx! {
            span { class: "agent-glyph {class}", title: "{kind.display_name()}",
                crate::logos::Logo { svg, size }
            }
        };
    }
    rsx! {
        span { class: "agent-glyph {class}", style: "color: {color};", title: "{kind.display_name()}", "{glyph}" }
    }
}

/// Brand color usable on the current background.
pub fn glyph_color(hex: &str, dark: bool) -> String {
    let h = hex.trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("80"), 16).unwrap_or(128) as f32 / 255.0;
    let lum = 0.2126 * v(0) + 0.7152 * v(2) + 0.0722 * v(4);
    if (dark && lum < 0.25) || (!dark && lum > 0.85) {
        "var(--fg)".to_string()
    } else {
        hex.to_string()
    }
}


/// Children that open and close by growing and shrinking (and fading).
/// They stay mounted until the close has played out, then leave the page.
#[component]
pub fn Collapse(open: bool, #[props(default)] class: Option<String>, children: Element) -> Element {
    let mut mounted = use_signal(|| open);
    let mut turn = use_signal(|| 0u32);
    use_effect(use_reactive!(|open| {
        let t = turn.peek().wrapping_add(1);
        turn.set(t);
        if open {
            mounted.set(true);
        } else if *mounted.peek() {
            spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(280)).await;
                if *turn.peek() == t {
                    mounted.set(false);
                }
            });
        }
    }));
    if !open && !mounted() {
        return rsx! {};
    }
    rsx! {
        div { class: format!("collapse{}{}", class.map(|c| format!(" {c}")).unwrap_or_default(), if open { " open" } else { "" }),
            div { class: "collapse-inner", {children} }
        }
    }
}

#[component]
pub fn Kbd(keys: Vec<&'static str>) -> Element {
    rsx! {
        span { class: "kbd",
            for k in keys {
                span { {crate::platform::key(k)} }
            }
        }
    }
}

#[component]
pub fn Toggle(on: bool, onchange: EventHandler<bool>) -> Element {
    rsx! {
        button { class: if on { "toggle on" } else { "toggle" }, onclick: move |_| onchange.call(!on) }
    }
}

/// A dropdown anchored to its trigger (the enclosing `.menu-anchor`).
/// Positioned with `position: fixed` against the window: it flips above or
/// below to whichever side has room, clamps to the window edges and caps its
/// height, so menus never get cut off by scroll containers or the window.
/// Arrow keys, Home / End, type-ahead, Enter and Escape work inside it.
#[component]
pub fn Dropdown(
    open: Signal<bool>,
    #[props(default = true)] up: bool,
    #[props(default = false)] right: bool,
    #[props(default)] class: Option<String>,
    children: Element,
) -> Element {
    let mut open = open;
    let id = use_hook(|| format!("dd-{}", crate::state::rand_id()));
    let is_open = open();
    // Closed, it stays a moment to fade out (clicks go through it then).
    let mut leaving = use_signal(|| false);
    let mut was_open = use_signal(|| false);
    let id2 = id.clone();
    use_effect(use_reactive!(|is_open| {
        if is_open {
            leaving.set(false);
            was_open.set(true);
            document::eval(&place_js(&id2, up, right));
        } else if *was_open.peek() && !*leaving.peek() {
            was_open.set(false);
            leaving.set(true);
            spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(110)).await;
                if !*open.peek() {
                    leaving.set(false);
                }
            });
        }
    }));
    // The first render after closing comes before the effect marks it
    // leaving: `was_open` keeps the menu mounted through it, or it would be
    // made anew, unplaced.
    if !is_open && !leaving() && !*was_open.peek() {
        return rsx! {};
    }
    let cls = format!("menu {} {} {}{}", if up { "up" } else { "down" }, if right { "right" } else { "" }, class.unwrap_or_default(), if is_open { "" } else { " in out" });
    rsx! {
        // Its close handler, clicked by the window's script (see the
        // pointerdown handler): the click stops here, so a row the menu sits
        // in (a project's "…") isn't clicked too.
        // While it fades out the backdrop stays, inert, under another class:
        // the same nodes keep the menu where it was placed (a changed
        // structure would make a new, unplaced menu).
        div { class: if is_open { "menu-backdrop" } else { "menu-leaving" }, onclick: move |e| { e.stop_propagation(); open.set(false); }, oncontextmenu: move |e| { e.prevent_default(); e.stop_propagation(); open.set(false); } }
        div { id: "{id}", class: "{cls}", style: "visibility: hidden;", role: "menu", onclick: move |e| e.stop_propagation(), {children} }
    }
}

/// JS that positions a menu next to its anchor inside the window and wires
/// its keyboard handling.
pub fn place_js(id: &str, _prefer_up: bool, align_right: bool) -> String {
    format!(
        r#"requestAnimationFrame(() => {{
  const m = document.getElementById('{id}'); if (!m) return;
  const anchor = m.parentElement; if (!anchor) return;
  const focusFirst = true;
  // A select's menu lines up with its button, not the box around it.
  const a = ((m.classList.contains('select-menu') && anchor.querySelector('.select-btn')) || anchor).getBoundingClientRect();
  const vw = window.innerWidth, vh = window.innerHeight, pad = 8, gap = 4;
  const cap = parseFloat(getComputedStyle(m).getPropertyValue('--menu-max')) || 440;
  m.style.position = 'fixed'; m.style.bottom = 'auto'; m.style.right = 'auto'; m.style.maxHeight = 'none';
  m.style.maxWidth = (vw - pad * 2) + 'px';
  if (m.classList.contains('select-menu') || m.classList.contains('center')) m.style.minWidth = Math.min(a.width, vw - pad * 2) + 'px';
  const mw = Math.min(m.offsetWidth, vw - pad * 2), mh = Math.min(m.scrollHeight, cap);
  const below = vh - a.bottom - pad - gap, above = a.top - pad - gap;
  const need = Math.min(mh, 260);
  // Below the button, as a dropdown does; above only when it doesn't fit
  // below and there's more room above.
  let up = below < need && above > below;
  const room = Math.max(120, up ? above : below);
  const h = Math.min(mh, room);
  const top = up ? Math.max(pad, a.top - gap - h) : Math.min(a.bottom + gap, vh - pad - h);
  let left = m.classList.contains('center') ? a.left + (a.width - mw) / 2 : {align_right} ? a.right - mw : a.left;
  left = Math.max(pad, Math.min(left, vw - mw - pad));
  m.style.left = left + 'px'; m.style.maxHeight = Math.min(cap, room) + 'px';
  if (up) {{ m.style.top = 'auto'; m.style.bottom = (vh - (a.top - gap)) + 'px'; }} else {{ m.style.top = top + 'px'; }}
  m.style.transformOrigin = (up ? 'bottom ' : 'top ') + ({align_right} ? 'right' : 'left');
  m.classList.toggle('flip-up', up);
  // It scrolls only when its content is clearly taller than it: checked once
  // it has settled after opening, and when its content changes.
  m.style.overflowY = 'hidden';
  const fit = () => {{ if (m.isConnected) m.style.overflowY = m.scrollHeight > m.clientHeight + 8 ? 'auto' : 'hidden'; }};
  setTimeout(() => {{ fit(); new MutationObserver(() => requestAnimationFrame(fit)).observe(m, {{ childList: true, subtree: true, characterData: true }}); }}, 320);
  m.style.visibility = 'visible'; m.classList.add('in');
  {keys}
}});"#,
        keys = MENU_KEYS_JS
    )
}

/// JS that places a menu opened at a point (right-click) fully inside the
/// window: it flips left / up when it would overflow and caps its height.
/// `focus` moves keyboard focus into the menu (not for edit menus, which
/// must leave focus in the text field they act on).
pub fn place_at_js(id: &str, x: f64, y: f64, focus: bool) -> String {
    format!(
        r#"requestAnimationFrame(() => {{
  const m = document.getElementById('{id}'); if (!m) return;
  const vw = window.innerWidth, vh = window.innerHeight, pad = 8, x = {x}, y = {y};
  const focusFirst = {focus};
  m.style.position = 'fixed'; m.style.maxHeight = (vh - pad * 2) + 'px'; m.style.maxWidth = (vw - pad * 2) + 'px';
  const w = m.offsetWidth, h = Math.min(m.scrollHeight, vh - pad * 2);
  let left = x + 2, top = y + 2;
  if (left + w > vw - pad) left = x - w - 2;
  if (top + h > vh - pad) top = y - h - 2;
  left = Math.max(pad, Math.min(left, vw - w - pad));
  top = Math.max(pad, Math.min(top, vh - h - pad));
  m.style.left = left + 'px'; m.style.top = top + 'px';
  m.style.transformOrigin = (top < y ? 'bottom ' : 'top ') + (left < x ? 'right' : 'left');
  m.style.visibility = 'visible'; m.classList.add('in');
  {keys}
}});"#,
        keys = MENU_KEYS_JS
    )
}

/// Keyboard handling shared by every menu (expects `m` and `focusFirst`).
const MENU_KEYS_JS: &str = r#"const items = () => [...m.querySelectorAll('button.menu-item:not(.disabled), button.mp-agent')].filter(b => b.offsetParent !== null && b.closest('.menu') === m);
  const checked = m.querySelector('.menu-item.checked, .menu-item .check');
  if (checked) (checked.closest('.menu-item') || checked).scrollIntoView({ block: 'nearest' });
  const s = m.querySelector('.menu-search input, input[autofocus]');
  if (s) s.focus({ preventScroll: true });
  else if (focusFirst) { const f = (checked && checked.closest('.menu-item')) || items()[0]; if (f) f.focus({ preventScroll: true }); }
  if (m.__keys) return; m.__keys = true;
  // Hovering a row with a submenu opens it, and closes any other open one.
  // While the pointer is still heading into an open submenu (crossing this
  // row on the way), it waits a moment instead.
  m.addEventListener('pointerover', (e) => {
    const t = e.target instanceof Element ? e.target.closest('.has-sub') : null;
    if (!t || t.closest('.menu') !== m || t.classList.contains('open') || t.classList.contains('disabled')) return;
    const subs = () => [...m.querySelectorAll(':scope > .sub-menu')];
    const open = () => {
      if (!t.isConnected || t.classList.contains('open')) return;
      for (const s of subs()) if (s.id + '-t' !== t.id) { const c = s.querySelector(':scope > .sub-close'); if (c) c.click(); }
      t.click();
    };
    clearTimeout(t.__open);
    // Heading into an open submenu: inside the triangle from where the
    // pointer left its row to the submenu's near edge (place_sub_js).
    const inTri = (p, x, y) => {
      const s = (a, b, c) => (a[0] - c[0]) * (b[1] - c[1]) - (b[0] - c[0]) * (a[1] - c[1]);
      const q = [x, y], d1 = s(q, p[0], p[1]), d2 = s(q, p[1], p[2]), d3 = s(q, p[2], p[0]);
      return !((d1 < 0 || d2 < 0 || d3 < 0) && (d1 > 0 || d2 > 0 || d3 > 0));
    };
    const heading = (s) => (s.__toward && performance.now() < s.__toward.until && inTri(s.__toward.tri, e.clientX, e.clientY)) || (s.__hold && performance.now() - s.__hold < 120);
    if (subs().some(heading)) {
      t.__open = setTimeout(() => { if (t.matches(':hover')) open(); }, 160);
    } else open();
  });
  let typed = '', typedT = null;
  m.addEventListener('keydown', (e) => {
    // A submenu inside this menu handles its own keys.
    if (e.target instanceof Element && e.target.closest('.menu') !== m) return;
    const list = items(); const i = list.indexOf(document.activeElement);
    const go = (n) => {
      if (!list.length) return; const t = list[(n + list.length) % list.length];
      // Moving to another row closes the submenus it didn't open.
      for (const c of m.querySelectorAll('.sub-menu > .sub-close')) if (c.parentElement.id + '-t' !== t.id) c.click();
      t.focus(); t.scrollIntoView({ block: 'nearest' });
    };
    if (m.classList.contains('sub-menu') && (e.key === 'Escape' || e.key === 'ArrowLeft')) {
      e.preventDefault(); e.stopPropagation();
      const t = document.getElementById(m.id + '-t'); if (t) t.focus({ preventScroll: true });
      const c = m.querySelector(':scope > .sub-close'); if (c) c.click();
    }
    else if (e.key === 'ArrowDown') { e.preventDefault(); go(i < 0 ? 0 : i + 1); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); go(i < 0 ? list.length - 1 : i - 1); }
    else if (e.key === 'Home' && e.target.tagName !== 'INPUT') { e.preventDefault(); go(0); }
    else if (e.key === 'End' && e.target.tagName !== 'INPUT') { e.preventDefault(); go(list.length - 1); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); const b = m.previousElementSibling; if (b && b.classList.contains('menu-backdrop')) b.click(); }
    else if (e.key === 'Tab') { e.preventDefault(); go(e.shiftKey ? i - 1 : i + 1); }
    else if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && e.target.tagName !== 'INPUT') {
      typed += e.key.toLowerCase(); clearTimeout(typedT); typedT = setTimeout(() => typed = '', 600);
      const hit = list.findIndex((b, j) => j !== i && b.innerText.trim().toLowerCase().startsWith(typed));
      if (hit >= 0) go(hit);
    }
  });"#;

/// A styled select (replaces native `<select>` so it matches the app and
/// stays inside the window). Long lists get a filter box.
#[component]
pub fn Select(
    value: String,
    options: Vec<(String, String)>,
    onchange: EventHandler<String>,
    #[props(default)] placeholder: Option<String>,
    #[props(default = false)] wide: bool,
    /// Shown before the choice (an agent's logo).
    #[props(default)]
    lead: Option<Element>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut filter = use_signal(String::new);
    let label = options
        .iter()
        .find(|(v, _)| *v == value)
        .map(|(_, l)| l.clone())
        .or(placeholder.clone())
        .unwrap_or_else(|| value.clone());
    let searchable = options.len() > 8;
    let f = filter.read().to_lowercase();
    let shown: Vec<(String, String)> = options.iter().filter(|(_, l)| f.is_empty() || l.to_lowercase().contains(&f)).cloned().collect();
    rsx! {
        div { class: if wide { "menu-anchor select wide" } else { "menu-anchor select" },
            button { class: if open() { "select-btn open" } else { "select-btn" }, "aria-haspopup": "listbox",
                onclick: move |_| { filter.set(String::new()); open.set(true); },
                if let Some(l) = lead { span { class: "select-lead", {l} } }
                span { class: "ellipsis", "{label}" }
                span { class: "chev", Icon { i: I::ChevronDown, size: 12 } }
            }
            Dropdown { open, up: false, right: true, class: "select-menu",
                if searchable {
                    div { class: "menu-search",
                        Icon { i: I::Search, size: 12 }
                        input { placeholder: "Filter…", value: "{filter}", autofocus: true, oninput: move |e| filter.set(e.value()) }
                    }
                }
                for (v, l) in shown {
                    {
                        let checked = v == value;
                        let v2 = v.clone();
                        rsx! {
                            MenuItem { key: "{v}", label: l.clone(), checked,
                                onclick: move |_| { open.set(false); onchange.call(v2.clone()); } }
                        }
                    }
                }
                if searchable && !f.is_empty() && options.iter().all(|(_, l)| !l.to_lowercase().contains(&f)) {
                    div { class: "menu-empty", "No matches" }
                }
            }
        }
    }
}

#[component]
pub fn MenuItem(
    label: String,
    #[props(default)] sub: Option<String>,
    #[props(default)] icon: Option<I>,
    #[props(default = false)] checked: bool,
    #[props(default = false)] danger: bool,
    #[props(default = false)] disabled: bool,
    onclick: EventHandler<()>,
    #[props(default)] lead: Option<Element>,
    /// Its tooltip (a project's path, what an option does).
    #[props(default)]
    title: Option<String>,
) -> Element {
    let cls = format!("menu-item{}{}{}", if danger { " danger" } else { "" }, if disabled { " disabled" } else { "" }, if checked { " checked" } else { "" });
    rsx! {
        button { class: "{cls}", title: title.unwrap_or_default(),
            onclick: move |e| {
                e.stop_propagation();
                if !disabled {
                    onclick.call(());
                }
            },
            if let Some(l) = lead { {l} }
            if let Some(i) = icon {
                span { class: "muted", Icon { i, size: 14 } }
            }
            span { class: "ellipsis", "{label}" }
            if let Some(s) = sub {
                span { class: "sub", "{s}" }
            }
            if checked {
                span { class: "check", Icon { i: I::Check, size: 13 } }
            }
        }
    }
}

/// A menu row that opens a menu of its own beside the one it's in: on hover,
/// a click, → or Enter. The menu it came from keeps its size and place; ← or
/// Escape go back to the row. The pointer on another row of that menu closes
/// it at once, unless it's heading into the submenu (see `place_sub_js`).
/// Leaving for anywhere else keeps it open.
#[component]
pub fn SubMenu(
    label: String,
    #[props(default)] icon: Option<I>,
    /// The current choice, faint before the arrow.
    #[props(default)]
    value: Option<String>,
    #[props(default = false)] disabled: bool,
    /// One of its submenu's choices is the one in use.
    #[props(default = false)]
    checked: bool,
    children: Element,
) -> Element {
    let mut open = use_signal(|| false);
    let mut keyed = use_signal(|| false);
    let id = use_hook(|| format!("sub-{}", crate::state::rand_id()));
    let is_open = open();
    let id2 = id.clone();
    use_effect(use_reactive!(|is_open| {
        if is_open {
            document::eval(&place_sub_js(&id2, *keyed.peek()));
        }
    }));
    let mut show = move |kb: bool| {
        keyed.set(kb);
        open.set(true);
    };
    let id3 = id.clone();
    let cls = format!("menu-item has-sub{}{}{}", if is_open { " open" } else { "" }, if disabled { " disabled" } else { "" }, if checked { " checked" } else { "" });
    rsx! {
        button { id: "{id}-t", class: "{cls}", "aria-haspopup": "menu", "aria-expanded": "{is_open}",
            // Hovering opens it too: the menu's script clicks it (MENU_KEYS_JS),
            // after the pointer stops heading into another submenu.
            onclick: move |e| { e.stop_propagation(); if !disabled { show(false) } },
            onkeydown: move |e: KeyboardEvent| {
                if !disabled && matches!(e.key(), Key::ArrowRight | Key::Enter) {
                    e.prevent_default();
                    if open() {
                        document::eval(&format!("const s = document.getElementById('{id3}'); const b = s && s.querySelector('button.menu-item:not(.disabled)'); if (b) b.focus();"));
                    } else {
                        show(true);
                    }
                }
            },
            if let Some(i) = icon {
                span { class: "muted", Icon { i, size: 14 } }
            }
            span { class: "ellipsis", "{label}" }
            if let Some(v) = value {
                span { class: "sub", "{v}" }
            }
            span { class: "sub-arrow", Icon { i: I::ChevronRight, size: 12 } }
        }
        if is_open {
            // Fixed from the start: it never takes room in the menu it came
            // from, even before it's placed.
            div { id: "{id}", class: "menu sub-menu", role: "menu", style: "position: fixed; left: 0; top: 0; visibility: hidden;",
                onclick: move |e| e.stop_propagation(),
                // Closed from its script: the pointer elsewhere in the menu, ← and Escape.
                span { class: "sub-close", hidden: true, onclick: move |e| { e.stop_propagation(); open.set(false); } }
                {children}
            }
        }
    }
}

/// Rows still loading in a menu: a soft shimmer where they'll be, the width
/// of each varying like real names do.
#[component]
pub fn MenuSkeleton(#[props(default = 2)] rows: usize, #[props(default = false)] two_line: bool) -> Element {
    const WIDTHS: [u8; 4] = [62, 44, 54, 38];
    rsx! {
        div { class: "menu-skel", "aria-busy": "true", "aria-label": "Loading",
            for i in 0..rows {
                div { key: "{i}", class: if two_line { "skel-row two" } else { "skel-row" },
                    span { class: "skel skel-dot" }
                    span { class: "skel-lines",
                        span { class: "skel skel-bar", style: "width: {WIDTHS[i % 4]}%;" }
                        if two_line { span { class: "skel skel-bar sm", style: "width: {WIDTHS[(i + 1) % 4] / 2 + 20}%;" } }
                    }
                }
            }
        }
    }
}

/// JS that places a submenu beside the row that opened it (`{id}-t`): right
/// of its menu, or left when there's no room, its first row level with that
/// row, inside the window.
pub fn place_sub_js(id: &str, focus: bool) -> String {
    format!(
        r#"requestAnimationFrame(() => {{
  const m = document.getElementById('{id}'), t = document.getElementById('{id}-t'); if (!m || !t) return;
  const focusFirst = {focus};
  const p = t.closest('.menu'); if (p) p.style.animation = 'none';
  const place = () => {{
    if (!m.isConnected || !t.isConnected) return;
    const vw = window.innerWidth, vh = window.innerHeight, pad = 8, gap = 2;
    m.style.position = 'fixed'; m.style.left = '0px'; m.style.top = '0px'; m.style.right = 'auto'; m.style.bottom = 'auto';
    m.style.maxHeight = (vh - pad * 2) + 'px'; m.style.maxWidth = (vw - pad * 2) + 'px';
    // Where (0, 0) lands: a transformed or filtered ancestor moves it.
    const o = m.getBoundingClientRect();
    const r = t.getBoundingClientRect(), pr = (p || t).getBoundingClientRect();
    const w = m.offsetWidth, h = Math.min(m.scrollHeight, vh - pad * 2);
    const inset = parseFloat(getComputedStyle(m).paddingTop) || 0;
    let left = pr.right + gap;
    const flip = left + w > vw - pad;
    if (flip) left = pr.left - gap - w;
    left = Math.max(pad, Math.min(left, vw - w - pad));
    const top = Math.max(pad, Math.min(r.top - inset, vh - h - pad));
    m.style.left = (left - o.left) + 'px'; m.style.top = (top - o.top) + 'px';
    m.style.overflowY = m.scrollHeight > h + 1 ? 'auto' : 'hidden';
    m.classList.toggle('flip-left', flip);
  }};
  place();
  // What it lists may arrive after it opens (rows loading): it's placed
  // again so it stays inside the window.
  if (!m.__placed) {{ m.__placed = true; new MutationObserver(() => requestAnimationFrame(place)).observe(m, {{ childList: true, subtree: true }}); }}
  // The pointer on another part of the menu it came from closes it at once,
  // unless it's on its way here: it left the row towards this submenu and
  // is still inside the triangle between where it left and this submenu's
  // near edge (for a moment). Anywhere else (outside the menus) keeps it.
  const close = () => {{ const c = m.querySelector(':scope > .sub-close'); if (c) c.click(); }};
  const inside = (r, x, y) => x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  const inTri = (a, b, c, x, y) => {{
    const s = (p, q, r) => (p[0] - r[0]) * (q[1] - r[1]) - (q[0] - r[0]) * (p[1] - r[1]);
    const d1 = s([x, y], a, b), d2 = s([x, y], b, c), d3 = s([x, y], c, a);
    return !((d1 < 0 || d2 < 0 || d3 < 0) && (d1 > 0 || d2 > 0 || d3 > 0));
  }};
  if (!t.__grace) {{
    t.__grace = true;
    t.addEventListener('pointerleave', (e) => {{
      const s = document.getElementById(t.id.slice(0, -2)); if (!s) return;
      const sr = s.getBoundingClientRect(), right = sr.left >= t.getBoundingClientRect().left;
      const nx = right ? sr.left : sr.right, ax = e.clientX + (right ? -6 : 6);
      s.__toward = {{ tri: [[ax, e.clientY], [nx, sr.top - 4], [nx, sr.bottom + 4]], until: performance.now() + 350 }};
    }});
  }}
  if (!m.__watch) {{
    const onMove = (e) => {{
      if (!m.isConnected) {{ document.removeEventListener('pointermove', onMove, true); return; }}
      const x = e.clientX, y = e.clientY;
      if (inside(m.getBoundingClientRect(), x, y)) {{ m.__toward = null; return; }}
      // On its row (or the edge the pointer left it by): nothing to do.
      if (inside(t.getBoundingClientRect(), x, y)) return;
      const g = m.__toward;
      if (g && performance.now() < g.until && inTri(g.tri[0], g.tri[1], g.tri[2], x, y)) {{ m.__hold = performance.now(); return; }}
      const over = e.target instanceof Element ? e.target : null;
      // Inside a submenu of its own: still in it.
      if (over && m.contains(over)) return;
      if (over && p && p.contains(over)) {{ document.removeEventListener('pointermove', onMove, true); close(); }}
    }};
    m.__watch = onMove;
    document.addEventListener('pointermove', onMove, true);
  }}
  m.style.visibility = 'visible'; m.classList.add('in');
  {keys}
}});"#,
        keys = MENU_KEYS_JS
    )
}

#[cfg(test)]
mod tests {
    use super::TypeScale;
    use lary_core::{Density, Settings, TextSize};

    fn scale(t: TextSize, d: Density) -> TypeScale {
        TypeScale::of(&Settings { text_size: t, density: d, ..Settings::default() })
    }

    #[test]
    fn default_text_keeps_its_sizes() {
        let s = scale(TextSize::Default, Density::Comfortable);
        let got: Vec<f64> = ["fs", "lh", "fs-prompt", "lh-prompt", "fs-composer", "lh-composer", "fs-steps", "lh-steps", "fs-tool", "lh-tool", "fs-code", "fs-side", "fs-term"].iter().map(|v| s.get(v)).collect();
        assert_eq!(got, [14.0, 24.0, 14.0, 22.0, 14.0, 20.0, 13.0, 20.0, 12.0, 16.0, 12.0, 13.0, 13.0]);
    }

    #[test]
    fn every_step_grows_together_on_whole_pixels() {
        for d in [Density::Comfortable, Density::Compact] {
            let steps: Vec<TypeScale> = TextSize::ALL.iter().map(|t| scale(*t, d)).collect();
            for s in &steps {
                for (k, v) in &s.vars {
                    if let Some(kind) = k.strip_prefix("lh") {
                        assert_eq!(v.fract(), 0.0, "{k} = {v}");
                        let fs = s.get(&format!("fs{kind}"));
                        assert!(*v > fs, "{k} {v} isn't taller than its text {fs}");
                    }
                }
            }
            for w in steps.windows(2) {
                for (k, v) in &w[1].vars {
                    assert!(*v >= w[0].get(k), "{k} shrinks from {} to {v}", w[0].get(k));
                }
            }
        }
    }
}
