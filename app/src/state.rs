//! Application state (signals) and every action the UI can take.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use dioxus::prelude::*;
use dioxus::core::spawn_forever;
use serde::{Deserialize, Serialize};
use lary_agents::{
    engine::TurnRecorder, events::PermissionRequest, git, AgentEvent, Detected, Reply, TurnControl, TurnHandle,
};
use lary_core::{
    lsf::{new_id, MediaSource},
    store::{import_key, ImportRecord},
    AccountAuth, AgentKind, BusySend, Config, Environment, Message, Part, Role, Session, SessionMode, SessionStatus, SessionSummary,
    Store, Theme, WorkspaceRef,
};
use lary_formats::ExportFormat;

static STORE: OnceLock<Store> = OnceLock::new();

/// Bumped when the deleted chats change (Settings → Sessions reads again).
pub static TRASH_SEEN: GlobalSignal<u32> = Signal::global(|| 0);

fn bump_trash() {
    *TRASH_SEEN.write() += 1;
}

/// A deleted chat gone for good, and the worktree Lary made for it (one
/// that was there before stays).
fn purge(id: &str) {
    if let Ok(s) = store().load_trashed(id) {
        if let (Environment::Worktree { path, branch, .. }, Some(ws)) = (&s.environment, &s.workspace) {
            // Larrier (Lary's old name) made `larrier/` branches.
            if branch.starts_with("lary/") || branch.starts_with("larrier/") {
                let _ = git::remove_worktree(&PathBuf::from(&ws.path), &PathBuf::from(path));
            }
        }
    }
    crate::keep::forget(id);
    let _ = store().purge(id);
}

/// Chats gone for good: the pictures no chat refers to any more go too, in
/// the background (it reads every chat's file).
fn sweep_media_later() {
    let _ = std::thread::Builder::new().name("media-sweep".into()).spawn(|| store().sweep_media());
}

/// When Lary started (for the loading screen's least time on screen).
pub fn boot_at() -> Instant {
    static AT: OnceLock<Instant> = OnceLock::new();
    *AT.get_or_init(Instant::now)
}

fn opening_marker_path() -> PathBuf {
    store().root().join("opening")
}

/// The chat Lary was opening at start when it last closed, if it closed
/// then: written before the last chat opens, removed once it has been open
/// a while (or Lary closes normally).
pub fn opening_marker() -> Option<String> {
    std::fs::read_to_string(opening_marker_path()).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

pub fn set_opening_marker(id: Option<&str>) {
    let p = opening_marker_path();
    match id {
        Some(id) => {
            let _ = std::fs::write(p, id);
        }
        None => {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Bumped when what an account's row reads outside the config changes (a
/// token or key in the keychain, a finished sign-in): the rows read again.
pub static ACCOUNTS_SEEN: GlobalSignal<u32> = Signal::global(|| 0);

/// What each running chat's agent was started with, by chat: what its
/// process runs as until it ends, whatever the chat is set to meanwhile.
/// What the agent reports of its plan's limits is that account's, and
/// nothing more is sent into a process whose chat has since been set to
/// another account, model or harness.
pub static RUNNING_AS: GlobalSignal<HashMap<String, Setup>> = Signal::global(HashMap::new);

/// What a chat runs with, as the user set it: a process keeps the ones it
/// was started with for as long as it lives (it can't change its sign-in,
/// and a message sent into it is answered by the model it has).
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub agent: AgentKind,
    /// `None`: an agent that has no accounts.
    pub account: Option<String>,
    /// As picked (`None`: the harness's default): only the user changes
    /// these, so a difference is a choice made since.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: bool,
    pub ultracode: bool,
}

impl Setup {
    pub fn of(s: &Session) -> Setup {
        Setup { agent: s.agent.clone(), account: s.account_id.clone(), model: s.model.clone(), effort: s.effort.clone().filter(|e| e != "ultracode"), fast: s.fast, ultracode: s.ultracode || s.effort.as_deref() == Some("ultracode") }
    }

    /// What of `now` (the chat as it's set) isn't what this was started
    /// with: the account first (it matters most), then the model.
    pub fn moved(&self, now: &Setup) -> Option<Moved> {
        if now.agent != self.agent {
            Some(Moved::Model)
        } else if now.account.is_some() && now.account != self.account {
            Some(Moved::Account)
        } else if (&now.model, &now.effort, now.fast, now.ultracode) != (&self.model, &self.effort, self.fast, self.ultracode) {
            Some(Moved::Model)
        } else {
            None
        }
    }
}

/// How a chat's setting differs from what its running agent started with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moved {
    Account,
    /// The model, its effort or speed, Ultracode, or the harness itself.
    Model,
}

pub fn recheck_accounts() {
    *ACCOUNTS_SEEN.write() += 1;
}

/// The sessions the sidebar and the rest show: Lary's own, and in
/// Companion mode every harness's too.
pub fn listed(cfg: &Config) -> Vec<lary_core::SessionSummary> {
    let all = store().list();
    match cfg.settings.session_mode {
        SessionMode::Companion => all,
        SessionMode::Normal => all.into_iter().filter(|s| s.managed).collect(),
    }
}

pub fn store() -> &'static Store {
    STORE.get_or_init(|| Store::open_default().expect("cannot open Lary data directory"))
}

/// Chats side by side: the chat area split into widgets, each a chat or a
/// place to choose one (`Pick`), side by side (`across`) or stacked, each
/// split sized by its first part's share (`at`). At most [`MAX_PANES`].
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panes {
    Chat(String),
    Pick(u64),
    Split { across: bool, at: f64, a: Box<Panes>, b: Box<Panes> },
}

/// The most widgets the chat area is split into (a quarter each).
pub const MAX_PANES: usize = 4;

impl Panes {
    /// A widget's key: its chat's id, or `pick:<n>`.
    pub fn key(&self) -> Option<String> {
        match self {
            Panes::Chat(id) => Some(id.clone()),
            Panes::Pick(n) => Some(format!("pick:{n}")),
            Panes::Split { .. } => None,
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Panes::Split { a, b, .. } => a.count() + b.count(),
            _ => 1,
        }
    }

    /// The widgets' keys, left to right and top to bottom.
    pub fn keys(&self) -> Vec<String> {
        match self {
            Panes::Split { a, b, .. } => {
                let mut v = a.keys();
                v.extend(b.keys());
                v
            }
            leaf => leaf.key().into_iter().collect(),
        }
    }

    /// The chats shown, in order.
    pub fn chats(&self) -> Vec<String> {
        self.keys().into_iter().filter(|k| !k.starts_with("pick:")).collect()
    }

    pub fn has(&self, key: &str) -> bool {
        self.keys().iter().any(|k| k == key)
    }

    /// The widget at the top right (the side panel's button is on it).
    pub fn top_right(&self) -> Option<String> {
        match self {
            Panes::Split { across: true, b, .. } => b.top_right(),
            Panes::Split { a, .. } => a.top_right(),
            leaf => leaf.key(),
        }
    }

    /// Widget `key` replaced by `with`.
    pub fn put(&mut self, key: &str, with: Panes) -> bool {
        match self {
            Panes::Split { a, b, .. } => a.put(key, with.clone()) || b.put(key, with),
            leaf if leaf.key().as_deref() == Some(key) => {
                *leaf = with;
                true
            }
            _ => false,
        }
    }

    /// Widget `key` taken out: the other side of its split takes the split's
    /// place. None when nothing is left.
    pub fn take(self, key: &str) -> Option<Panes> {
        match self {
            Panes::Split { across, at, a, b } => match (a.take(key), b.take(key)) {
                (Some(a), Some(b)) => Some(Panes::Split { across, at, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
            leaf if leaf.key().as_deref() == Some(key) => None,
            leaf => Some(leaf),
        }
    }

    /// Widget `key` and the other side of its split change places.
    pub fn swap(&mut self, key: &str) -> bool {
        match self {
            Panes::Split { a, b, .. } => {
                if a.key().as_deref() == Some(key) || b.key().as_deref() == Some(key) {
                    std::mem::swap(a, b);
                    true
                } else {
                    a.swap(key) || b.swap(key)
                }
            }
            _ => false,
        }
    }

    /// The split at `path` ("a", "ab", …: the sides taken from the top)
    /// sized to `at`.
    pub fn set_at(&mut self, path: &str, at: f64) {
        let Panes::Split { a, b, at: share, .. } = self else { return };
        match path.chars().next() {
            None => *share = at.clamp(0.15, 0.85),
            Some('a') => a.set_at(&path[1..], at),
            Some(_) => b.set_at(&path[1..], at),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum View {
    Home,
    Agent(String),
    /// A subagent's transcript (a Task tool call inside a session).
    Subagent { session: String, tool: String },
    Settings(SettingsTab),
    Automations,
    Customize,
}

impl View {
    /// Views that live in the chat tab strip.
    pub fn is_tab(&self) -> bool {
        matches!(self, View::Agent(_) | View::Subagent { .. })
    }

    /// The session a tab belongs to.
    pub fn session_id(&self) -> Option<&str> {
        match self {
            View::Agent(id) => Some(id),
            View::Subagent { session, .. } => Some(session),
            _ => None,
        }
    }
}

/// A subagent chat open next to its session. A window shows one session:
/// its own tab always comes first and is never replaced; its subagents open
/// beside it as tabs: a single click opens a preview tab (italic)
/// that the next one replaces, and double-click keeps it. Another session
/// never joins as a tab; it opens side by side instead.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ChatTab {
    pub view: View,
    pub preview: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SettingsTab {
    Profile,
    General,
    Appearance,
    Usage,
    /// How agents run (Settings → Agents).
    AgentSettings,
    /// The installed agents, labelled Harnesses (kept as `Agents` so saved
    /// window state still opens it).
    Agents,
    Accounts,
    Models,
    SourceControl,
    Sessions,
    Workspaces,
    Shortcuts,
    About,
}

impl SettingsTab {
    /// The pages listed. Accounts and Models are part of Harnesses now
    /// (`Agents`); they stay as views so saved window state still opens.
    pub const ALL: [SettingsTab; 11] = [
        SettingsTab::Profile,
        SettingsTab::General,
        SettingsTab::Appearance,
        SettingsTab::Usage,
        SettingsTab::AgentSettings,
        SettingsTab::Agents,
        SettingsTab::SourceControl,
        SettingsTab::Sessions,
        SettingsTab::Workspaces,
        SettingsTab::Shortcuts,
        SettingsTab::About,
    ];
    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::Profile => "Profile",
            SettingsTab::General => "General",
            SettingsTab::Appearance => "Appearance",
            SettingsTab::Usage => "Plan & Usage",
            SettingsTab::SourceControl => "Source Control",
            SettingsTab::AgentSettings => "Agents",
            SettingsTab::Agents => "Harnesses",
            SettingsTab::Accounts => "Accounts",
            SettingsTab::Models => "Models & API Keys",
            SettingsTab::Sessions => "Sessions",
            SettingsTab::Workspaces => "Projects",
            SettingsTab::Shortcuts => "Keyboard Shortcuts",
            SettingsTab::About => "About",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum RightTab {
    /// Launcher tiles (Changes / Browser / Terminal / File).
    Home,
    Changes,
    Browser,
    Terminal,
    Files,
    /// Background shells, monitors and subagents of the session.
    Tasks,
}

/// A tool tab in the side panel. Like chat tabs, a newly opened tool is a
/// preview (italic) that the next one replaces until it is double-clicked.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PanelTab {
    pub tab: RightTab,
    pub preview: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Modal {
    Rename(String),
    ConfirmDelete(String),
    Export(String),
    AddAccount(AgentKind),
    /// Edit an API account (its id).
    EditAccount(String),
    /// An account's name (its id).
    RenameAccount(String),
    /// A setup token's or an API key account's token or key (its id).
    AccountSecret(String),
    AddCustomAgent,
    AddWorkspace,
    /// A project: a new one (its folder, when known), or one to edit (its id).
    Project(Option<String>, Option<String>),
    /// A release's notes; `true` when Lary was just updated to it.
    WhatsNew(String, bool),
    /// File → Import Session: a harness session on this computer, or a file.
    ImportSession,
    /// A chat's name, icon and colour, pinned and archived (its id).
    EditChat(String),
    /// Delete a deleted chat for good (its id), or all of them (`None`).
    PurgeChats(Option<String>),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Ui {
    pub sidebar_open: bool,
    pub right_open: bool,
    /// An empty widget in focus (`pick:<n>`) instead of the chat shown: a
    /// chat opened from the sidebar goes into it.
    pub pane_focus: Option<String>,
    /// The side panel over the whole chat area (full screen), until it's
    /// out again.
    pub panel_full: bool,
    /// A widget over the whole chat area (full screen), the others kept as
    /// they are until it's out again.
    pub pane_full: Option<String>,
    /// Split into widgets with the side panel open: the widgets' share of
    /// the width (the panel has the rest), as dragged.
    pub panel_at: f64,
    /// The side panel's active tab (`Home` when none is open).
    pub right_tab: RightTab,
    pub right_tabs: Vec<PanelTab>,
    pub palette_open: bool,
    pub palette_query: String,
    pub sidebar_query: String,
    pub collapsed: BTreeSet<String>,
    pub expanded_sections: BTreeSet<String>,
    pub dark: bool,
    pub system_dark: bool,
    pub modal: Option<Modal>,
    pub browser_url: String,
    pub focus_composer: u64,
    /// File to reveal in the right pane (changes or files tab).
    pub reveal_file: Option<String>,
    pub maximized: bool,
    /// Session context menu at a window position.
    pub ctx: Option<CtxMenu>,
    /// Lary's own right-click menu for everything else.
    pub gctx: Option<GlobalCtx>,
    /// Back / forward navigation.
    pub history: Vec<View>,
    pub hist_pos: usize,
    /// Projects expanded / collapsed by the user (overrides the default).
    pub repo_open: BTreeSet<String>,
    pub repo_closed: BTreeSet<String>,
    /// Open top-level menu in the menu bar.
    pub menubar: Option<&'static str>,
    /// Window width in CSS px (for the narrow layout).
    pub win_w: f64,
    /// The sidebar as it was before the window went narrow (where it's an
    /// overlay, closed on the way in): back when the window widens again.
    pub sidebar_wide: Option<bool>,
    /// Image shown full-size.
    pub lightbox: Option<String>,
    /// Attachments produced outside the composer (paste, drop, menus) that
    /// the visible composer picks up.
    pub attach_inbox: Vec<Part>,
    /// What Customize opens on (from `/mcp`): a kind of item, an agent.
    pub customize_focus: Option<(Option<lary_agents::harness::ItemKind>, Option<AgentKind>)>,
    /// Agents that were interrupted when Lary last closed.
    pub interrupted: Vec<String>,
    /// Text to insert into a composer: (session, text); `None` is the new
    /// agent composer.
    pub compose_inbox: Vec<(Option<String>, String)>,
    /// Objects for a composer's text, with a picture to attach alongside:
    /// (session, object, picture); `None` is the new agent composer.
    pub chip_inbox: Vec<(Option<String>, crate::ui::mentions::MentionChip, Option<Part>)>,
    /// Messages taken back from the agent, for their chat's composer to
    /// hold again (text, objects, images and files).
    pub restore_inbox: Vec<(String, Queued)>,
    /// Messages sent into a turn that are being taken back (their keys).
    pub unsteering: HashSet<u64>,
    /// Right-click menu of a chat tab.
    pub tab_ctx: Option<TabCtx>,
    /// An agent's terminal shown read-only in the Terminal tab:
    /// (session id, shell tool call id).
    pub agent_term: Option<(String, String)>,
    /// The harness whose page Settings → Harnesses shows (`None`: the list).
    pub models_agent: Option<AgentKind>,
    /// Lary is starting: its loading screen shows until the window is ready
    /// (the last chat opened, or Home), with what it's doing under the logo.
    pub booting: bool,
    pub boot_note: String,
    /// The chat being opened: the chat area is greyed meanwhile; the rest
    /// of the window keeps working.
    pub opening: Option<String>,
    /// Chats that couldn't be opened, and why (a badge on their row).
    pub chat_issues: HashMap<String, String>,
    /// The last chat, not opened again at start, and why (shown on Home).
    pub startup_issue: Option<(String, String)>,
    /// The chat whose name is being edited in place in the sidebar.
    pub renaming: Option<String>,
    /// In which of its rows (a pinned chat is listed twice: "pin" and
    /// "list"); `None`: the first it has.
    pub renaming_place: Option<&'static str>,
}

impl Ui {
    /// Show a side-panel tool: an open tab is shown, otherwise the preview
    /// tab is replaced (or a tab added). `keep` opens it as a regular tab.
    pub fn open_panel(&mut self, tab: RightTab, keep: bool) {
        self.right_open = true;
        if tab != RightTab::Home {
            show_tab(&mut self.right_tabs, tab, keep);
        }
        self.right_tab = tab;
    }

    /// Turn a preview tab into a regular one.
    pub fn keep_panel(&mut self, tab: RightTab) {
        if let Some(t) = self.right_tabs.iter_mut().find(|t| t.tab == tab) {
            t.preview = false;
        }
    }

    pub fn close_panel(&mut self, tab: RightTab) {
        let Some(i) = self.right_tabs.iter().position(|t| t.tab == tab) else { return };
        self.right_tabs.remove(i);
        if self.right_tab == tab {
            self.right_tab = self.right_tabs.get(i).or_else(|| i.checked_sub(1).and_then(|j| self.right_tabs.get(j))).map(|t| t.tab).unwrap_or(RightTab::Home);
        }
    }
}

/// Put a side-panel tool among the tabs: a tab it has stays (made regular
/// with `keep`), otherwise it takes the preview tab's place or is added.
pub fn show_tab(tabs: &mut Vec<PanelTab>, tab: RightTab, keep: bool) {
    if let Some(t) = tabs.iter_mut().find(|t| t.tab == tab) {
        t.preview &= !keep;
    } else if let Some(t) = tabs.iter_mut().find(|t| t.preview).filter(|_| !keep) {
        t.tab = tab;
    } else {
        tabs.push(PanelTab { tab, preview: !keep });
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct TabCtx {
    pub view: View,
    pub x: f64,
    pub y: f64,
}

/// Editing a past prompt: one at a time on screen. Each chat keeps its own
/// (through a switch to another chat, a restart or an update); switching
/// to another prompt in the same chat with changed text asks to keep
/// editing or discard first.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct EditState {
    pub msg: Option<String>,
    /// The chat the prompt is in.
    #[serde(default)]
    pub session: Option<String>,
    pub original: String,
    pub draft: String,
    /// The objects (@file, /skill, @chat...) the draft's text holds.
    pub mentions: Vec<crate::ui::mentions::MentionChip>,
    /// The prompt's images and files, as they will be resent.
    pub attachments: Vec<Part>,
    pub original_attachments: Vec<Part>,
    /// A switch waiting for "Discard": the prompt to edit next, or `None`
    /// to just stop editing.
    #[serde(skip)]
    pub confirm: Option<Option<EditTarget>>,
}

/// A prompt to edit: its id, text and attachments.
pub type EditTarget = (String, String, Vec<Part>);

impl EditState {
    pub fn dirty(&self) -> bool {
        self.msg.is_some() && (self.draft.trim() != self.original.trim() || self.attachments != self.original_attachments)
    }
}

/// Where updating Lary stands.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(crate::update::Release),
    Downloading { version: String, got: u64, total: u64 },
    /// Downloaded and checked: restarting puts it in place.
    Ready { version: String, path: PathBuf },
    Failed(String),
}

/// A follow-up waiting for the agent to finish its current turn.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Queued {
    pub id: u64,
    pub text: String,
    pub attachments: Vec<Part>,
}

/// What was under the pointer when the user right-clicked.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct GlobalCtx {
    pub x: f64,
    pub y: f64,
    pub editable: bool,
    pub selection: String,
    pub link: Option<String>,
    pub code: Option<String>,
    pub path: Option<String>,
    pub image: Option<String>,
    /// A misspelled word right-clicked in a text box.
    pub spell: Option<Misspelling>,
}

/// A misspelled word in a text box: where it is and what it might be.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Misspelling {
    pub word: String,
    pub start: usize,
    pub end: usize,
    pub suggestions: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CtxMenu {
    pub session_id: String,
    pub x: f64,
    pub y: f64,
    /// Which of the chat's rows it came from (a pinned chat has two).
    pub place: &'static str,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
}

/// Composer selections for the next new agent.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Draft {
    pub agent: AgentKind,
    pub model: Option<String>,
    /// Option of the agent's first mode group (see `AgentSpec::mode_groups`).
    pub mode: Option<String>,
    /// Option of its second group (permissions / autonomy).
    pub permission: Option<String>,
    /// Reasoning effort; `None` follows the agent's default.
    pub effort: Option<String>,
    /// Claude Code's fast mode.
    pub fast: bool,
    /// Claude Code's Ultracode.
    #[serde(default)]
    pub ultracode: bool,
    pub account_id: Option<String>,
    /// The agent's own named agent the new chat runs as (Claude Code's
    /// `--agent`).
    pub run_as: Option<String>,
    pub workspace: Option<String>,
    pub worktree: bool,
    /// With `worktree`: run in this worktree that's already there instead
    /// of a new one.
    #[serde(default)]
    pub existing_worktree: Option<String>,
    /// The branch a new worktree starts from (else what's checked out).
    #[serde(default)]
    pub base_branch: Option<String>,
}

impl Draft {
    /// Run the next chat in project `path` (Home when `None`): what was
    /// picked for the last project's worktrees doesn't carry over.
    pub fn set_workspace(&mut self, path: Option<String>) {
        if self.workspace != path {
            self.existing_worktree = None;
            self.base_branch = None;
        }
        self.workspace = path;
    }
}

#[derive(Clone, Copy)]
pub struct App {
    pub config: Signal<Config>,
    pub sessions: Signal<Vec<SessionSummary>>,
    /// Loaded sessions, one signal each so a streaming agent only re-renders
    /// the views showing that session.
    pub open: Signal<HashMap<String, Signal<Session>>>,
    pub view: Signal<View>,
    pub running: Signal<HashMap<String, TurnControl>>,
    /// What each running agent is waiting for, oldest first.
    pub permissions: Signal<HashMap<String, Vec<PermissionRequest>>>,
    pub detected: Signal<Vec<Detected>>,
    pub ui: Signal<Ui>,
    pub toasts: Signal<Vec<Toast>>,
    pub sync_status: Signal<String>,
    pub draft: Signal<Draft>,
    /// Follow-ups queued per session while its agent is working.
    pub queue: Signal<HashMap<String, Vec<Queued>>>,
    /// Messages sent into a running turn that the agent hasn't taken in yet.
    pub steering: Signal<HashMap<String, Vec<Queued>>>,
    /// Sessions the user stopped: their queue waits instead of sending,
    /// unless the stop was to send a message now.
    pub stopping: Signal<HashMap<String, bool>>,
    /// Chat tabs in the header.
    pub tabs: Signal<Vec<ChatTab>>,
    /// Chats side by side (None: the chat shown alone): the chat on screen
    /// is one of them, the widget in focus.
    pub panes: Signal<Option<Panes>>,
    /// The prompt being edited in place (one at a time).
    pub editing: Signal<EditState>,
    /// Session being dragged (sidebar row or tab), for the drop targets.
    pub drag: Signal<Option<String>>,
    /// Sessions another app (a terminal CLI, an IDE) is writing right now:
    /// id → when Lary first saw it live. See `crate::live`.
    pub live: Signal<HashMap<String, Instant>>,
    /// Running sessions whose agent finished its reply while background work
    /// (subagents, commands) keeps the turn open: not "generating".
    pub idle: Signal<HashSet<String>>,
    /// Running sessions whose agent's reply stopped at subagents it started
    /// and waits for them: it isn't writing itself, its subagents are.
    pub delegating: Signal<HashSet<String>>,
    pub update: Signal<UpdateState>,
    /// Each agent's own models and defaults, by agent id (see
    /// `crate::agent_models`).
    pub native_models: Signal<HashMap<String, lary_agents::models::AgentModels>>,
    /// Agents whose models are being re-read.
    pub models_refreshing: Signal<HashSet<String>>,
}

/// Signals owned by the root scope so background tasks can use them for the
/// app's whole lifetime.
fn root_signal<T: 'static>(v: T) -> Signal<T> {
    Signal::new_in_scope(v, ScopeId::ROOT)
}

pub fn use_app() -> App {
    use_context::<App>()
}

/// Subscribe to one piece of the UI state: the component re-renders only
/// when that piece changes, not on every UI update.
pub fn use_ui<T: PartialEq + 'static>(f: impl Fn(&Ui) -> T + 'static) -> Memo<T> {
    let app = use_app();
    use_memo(move || f(&app.ui.read()))
}

impl App {
    pub fn new() -> App {
        let cfg = store().load_config();
        // Accounts with a folder of their own: their sessions are read too.
        lary_formats::set_account_homes(account_homes(&cfg));
        let draft = Draft {
            agent: cfg.settings.default_agent.clone(),
            model: None,
            mode: None,
            permission: None,
            effort: None,
            fast: false,
            ultracode: false,
            account_id: None,
            run_as: None,
            workspace: cfg.workspaces.first().map(|w| w.path.clone()),
            worktree: cfg.settings.use_worktrees,
            existing_worktree: None,
            base_branch: None,
        };
        // A message left on the new agent screen comes back with its picks.
        let draft = crate::keep::load().unwrap_or(draft);
        let ui = Ui {
            sidebar_open: true,
            right_open: cfg.settings.right_panel_open,
            pane_focus: None,
            panel_full: false,
            pane_full: None,
            panel_at: crate::keep::value::<f64>(crate::keep::WINDOW, "panes.panel").filter(|a| (0.2..=0.9).contains(a)).unwrap_or(0.62),
            right_tab: RightTab::Changes,
            right_tabs: vec![PanelTab { tab: RightTab::Changes, preview: false }],
            palette_open: false,
            palette_query: String::new(),
            sidebar_query: String::new(),
            collapsed: BTreeSet::new(),
            expanded_sections: BTreeSet::new(),
            dark: cfg.settings.theme == Theme::Dark,
            system_dark: false,
            modal: None,
            browser_url: "http://localhost:3000".into(),
            focus_composer: 0,
            reveal_file: None,
            maximized: false,
            ctx: None,
            gctx: None,
            history: vec![View::Home],
            hist_pos: 0,
            repo_open: cfg.settings.sidebar_opened.iter().cloned().collect(),
            repo_closed: cfg.settings.sidebar_closed.iter().cloned().collect(),
            menubar: None,
            win_w: 1400.0,
            sidebar_wide: None,
            lightbox: None,
            attach_inbox: Vec::new(),
            customize_focus: None,
            interrupted: Vec::new(),
            compose_inbox: Vec::new(),
            chip_inbox: Vec::new(),
            restore_inbox: Vec::new(),
            unsteering: HashSet::new(),
            tab_ctx: None,
            agent_term: None,
            models_agent: None,
            booting: {
                boot_at();
                true
            },
            boot_note: String::new(),
            opening: None,
            chat_issues: HashMap::new(),
            startup_issue: None,
            renaming: None,
            renaming_place: None,
        };
        App {
            sessions: root_signal(listed(&cfg)),
            config: root_signal(cfg),
            open: root_signal(HashMap::new()),
            view: root_signal(View::Home),
            running: root_signal(HashMap::new()),
            permissions: root_signal(HashMap::new()),
            detected: root_signal(Vec::new()),
            ui: root_signal(ui),
            toasts: root_signal(Vec::new()),
            sync_status: root_signal(String::new()),
            draft: root_signal(draft),
            queue: root_signal(crate::keep::queues()),
            steering: root_signal(HashMap::new()),
            stopping: root_signal(HashMap::new()),
            tabs: root_signal(Vec::new()),
            panes: root_signal(None),
            editing: root_signal(EditState::default()),
            drag: root_signal(None),
            live: root_signal(HashMap::new()),
            idle: root_signal(HashSet::new()),
            delegating: root_signal(HashSet::new()),
            update: root_signal(UpdateState::default()),
            native_models: root_signal(crate::agent_models::load()),
            models_refreshing: root_signal(HashSet::new()),
        }
    }

    // ------------------------------------------------------------- basics

    pub fn toast(mut self, text: impl Into<String>) {
        self.push_toast(text.into(), false);
    }

    pub fn toast_err(mut self, text: impl Into<String>) {
        self.push_toast(text.into(), true);
    }

    fn push_toast(&mut self, text: String, error: bool) {
        let id = rand_id();
        self.toasts.write().push(Toast { id, text, error });
        let mut toasts = self.toasts;
        spawn_forever(async move {
            tokio::time::sleep(Duration::from_millis(if error { 6500 } else { 3200 })).await;
            toasts.write().retain(|t| t.id != id);
        });
    }

    pub fn refresh_sessions(mut self) {
        let list = listed(&self.config.peek());
        self.sessions.set(list);
    }

    /// Companion mode: every harness's sessions, kept in sync.
    pub fn companion(&self) -> bool {
        self.config.peek().settings.session_mode == SessionMode::Companion
    }

    /// Switch between Lary's own sessions and every harness's.
    pub fn switch_session_mode(self, mode: SessionMode) {
        self.update_config(|c| c.settings.session_mode = mode);
        crate::live::restart(self);
        self.refresh_sessions();
        if mode == SessionMode::Companion && self.config.peek().settings.auto_import {
            self.sync_imports(true);
        }
    }

    /// File → Import Session.
    pub fn open_import_session(mut self) {
        crate::native_sessions::refresh();
        self.ui.write().modal = Some(Modal::ImportSession);
    }

    /// Make a harness's session Lary's own and open it. False when it
    /// couldn't (the reason is shown).
    pub async fn import_native_session(mut self, info: lary_formats::NativeSessionInfo) -> bool {
        let title = crate::native_sessions::title(&info);
        let err = match tokio::task::spawn_blocking(move || lary_formats::import_one(store(), &info)).await {
            Ok(Ok(id)) => {
                self.ui.write().modal = None;
                self.refresh_sessions();
                self.open_session(&id);
                self.toast(format!("Imported “{title}”"));
                return true;
            }
            Ok(Err(e)) => format!("{e:#}"),
            Err(e) => e.to_string(),
        };
        self.toast_err(format!("Couldn't import “{title}”: {err}"));
        false
    }

    pub fn save_config(self) {
        if let Err(e) = store().save_config(&self.config.read()) {
            self.toast_err(format!("Could not save settings: {e}"));
        }
    }

    pub fn update_config(mut self, f: impl FnOnce(&mut Config)) {
        f(&mut self.config.write());
        self.save_config();
    }

    /// Open or close a sidebar group, remembered across launches.
    pub fn set_group_open(mut self, key: &str, open: bool) {
        {
            let mut ui = self.ui.write();
            if open {
                ui.repo_closed.remove(key);
                ui.repo_open.insert(key.to_string());
            } else {
                ui.repo_open.remove(key);
                ui.repo_closed.insert(key.to_string());
            }
        }
        let (opened, closed) = {
            let ui = self.ui.peek();
            (ui.repo_open.iter().cloned().collect(), ui.repo_closed.iter().cloned().collect())
        };
        self.update_config(|c| {
            c.settings.sidebar_opened = opened;
            c.settings.sidebar_closed = closed;
        });
    }

    pub fn apply_theme(mut self) {
        let theme = self.config.read().settings.theme;
        let sys = self.ui.read().system_dark;
        self.ui.write().dark = match theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => sys,
        };
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.read().contains_key(id)
    }

    /// The agent is writing its reply: running, and not only waiting on
    /// background work it started.
    pub fn generating(&self, id: &str) -> bool {
        self.is_running(id) && !self.idle.read().contains(id)
    }

    /// The agent itself is writing its reply: not done, and not only waiting
    /// on its subagents (a message then goes straight in).
    pub fn replying(&self, id: &str) -> bool {
        self.generating(id) && !self.delegating.read().contains(id)
    }

    /// Mid-turn in the agent's own app (a terminal CLI, Claude's or Cursor's
    /// app), not run by Lary: Lary can't reach that process, and
    /// running the agent here at the same time would fork the conversation.
    pub fn running_elsewhere(&self, id: &str) -> bool {
        !self.is_running(id) && self.is_active(id)
    }

    /// Whether an agent is working on this session right now — run by
    /// Lary, or mid-turn in its own app (a terminal CLI, an IDE) as seen
    /// through live sync. Everything that shows "running" uses this.
    pub fn is_active(&self, id: &str) -> bool {
        if self.is_running(id) {
            return true;
        }
        let live = self.live.read().contains_key(id);
        self.sessions.read().iter().find(|s| s.id == id).map(|s| external_active(s, live)).unwrap_or(false)
    }

    /// Ids of every session an agent is working on right now.
    pub fn active_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.running.read().keys().cloned().collect();
        let live = self.live.read();
        for s in self.sessions.read().iter() {
            if !ids.contains(&s.id) && external_active(s, live.contains_key(&s.id)) {
                ids.push(s.id.clone());
            }
        }
        ids
    }

    pub fn current_id(&self) -> Option<String> {
        match &*self.view.read() {
            View::Agent(id) => Some(id.clone()),
            _ => None,
        }
    }

    pub fn current_session(&self) -> Option<Session> {
        let id = self.current_id()?;
        self.peek_session(&id, |s| s.clone())
    }

    /// The signal of a loaded session. Reading it in a component subscribes
    /// that component to this session only.
    pub fn session_sig(&self, id: &str) -> Option<Signal<Session>> {
        self.open.read().get(id).copied()
    }

    /// Read a loaded session, subscribing the calling component to it.
    pub fn with_session<R>(&self, id: &str, f: impl FnOnce(&Session) -> R) -> Option<R> {
        let sig = self.open.read().get(id).copied()?;
        let s = sig.read();
        Some(f(&s))
    }

    /// Read a loaded session without subscribing (event handlers, tasks).
    pub fn peek_session<R>(&self, id: &str, f: impl FnOnce(&Session) -> R) -> Option<R> {
        let sig = self.open.peek().get(id).copied()?;
        let s = sig.peek();
        Some(f(&s))
    }

    /// Change a loaded session in memory (no save).
    pub fn mutate_session<R>(&self, id: &str, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
        let mut sig = self.open.peek().get(id).copied()?;
        let mut s = sig.write();
        Some(f(&mut s))
    }

    pub fn is_loaded(&self, id: &str) -> bool {
        self.open.peek().contains_key(id)
    }

    /// Add or replace a loaded session.
    fn put_session(mut self, s: Session) {
        let existing = self.open.peek().get(&s.id).copied();
        match existing {
            Some(mut sig) => sig.set(s),
            None => {
                let id = s.id.clone();
                let sig = root_signal(s);
                self.open.write().insert(id, sig);
            }
        }
    }

    /// Each time a save has written finished subagents' transcripts to files
    /// of their own, the chat in memory lets go of them: it keeps a digest of
    /// each (what its card shows) and where the file is. A long chat's
    /// subagents are most of what it holds.
    pub fn let_go_of_moved(self) {
        spawn_forever(async move {
            loop {
                moved_signal().notified().await;
                let moved: Vec<_> = moved_out().lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
                for (id, moved) in moved {
                    let _m = crate::perf::mark("let go of subagents' transcripts");
                    // (Unsubscribed first: a chat not loaded any more has
                    // nothing to let go of.)
                    let Some(mut sig) = self.open.peek().get(&id).copied() else { continue };
                    // Only if one of them is still the transcript that was
                    // written (nothing drawn changes otherwise).
                    let any = {
                        let s = sig.peek();
                        moved.iter().any(|m| s.messages.iter().rev().flat_map(|x| x.tool_calls()).any(|t| t.id == m.tool_id && t.subagent_at.is_none() && t.subagent.same(&m.was)))
                    };
                    if any {
                        lary_core::store::apply_moved(&mut sig.write().messages, moved);
                    }
                }
            }
        });
    }

    /// Persist a session in the background and update its sidebar row now.
    pub fn save_session(self, s: &Session) {
        self.put_row(s.summary());
        save_async(s.clone());
    }

    /// A session's sidebar row, in its place by time; left out when the
    /// mode doesn't show it (a harness's session in Normal mode).
    fn put_row(mut self, sum: SessionSummary) {
        let shown = sum.managed || self.companion();
        let mut list = self.sessions.write();
        if let Some(i) = list.iter().position(|x| x.id == sum.id) {
            list.remove(i);
        }
        if shown {
            let at = list.partition_point(|x| x.updated_at > sum.updated_at);
            list.insert(at, sum);
        }
    }

    /// A session changed outside Lary (live sync, already saved): show the
    /// new contents wherever it is open and update its sidebar row.
    pub fn apply_external(self, s: Session) {
        self.put_row(s.summary());
        if self.is_loaded(&s.id) {
            self.put_session(s);
        }
    }

    /// Save a loaded session by id.
    fn save_loaded(self, id: &str) {
        if let Some(snap) = self.peek_session(id, |s| s.clone()) {
            self.save_session(&snap);
        }
    }

    // ------------------------------------------------------------- navigation

    /// Switch views, recording the move for back / forward.
    pub fn navigate(mut self, v: View) {
        // A chat not loaded yet loads first, off the UI thread.
        if let Some(id) = v.session_id().filter(|id| !self.is_loaded(id)).map(String::from) {
            return self.load_then(&id, move |app| app.navigate(v), |_| {});
        }
        if v.is_tab() {
            self.ensure_tab(&v, false);
        }
        if *self.view.peek() == v {
            return;
        }
        {
            let mut ui = self.ui.write();
            let pos = ui.hist_pos;
            ui.history.truncate(pos + 1);
            ui.history.push(v.clone());
            if ui.history.len() > 100 {
                ui.history.remove(0);
            }
            ui.hist_pos = ui.history.len() - 1;
        }
        self.set_view(v);
    }

    /// Show `v`. The side panel is one for every chat (open or shut, its
    /// tabs), showing the chat shown; each chat's browser tabs are its own,
    /// swapped in with it. Leaving the new agent screen with a message in it
    /// lists that message in the sidebar as a draft.
    pub fn set_view(mut self, v: View) {
        if let Some(id) = v.session_id().filter(|id| !self.is_loaded(id)).map(String::from) {
            return self.load_then(&id, move |app| app.set_view(v), |_| {});
        }
        let (old, was_home) = {
            let cur = self.view.peek();
            (cur.session_id().map(String::from), *cur == View::Home)
        };
        let new = v.session_id().map(String::from);
        if old != new {
            if let Some(n) = &new {
                crate::browser_host::set_owner(n);
            }
            self.swap_edit(new.as_deref());
        }
        if was_home && v != View::Home {
            crate::keep::list_home();
        }
        self.view.set(v);
        // A moment after moving on, chats nothing uses give their memory back.
        if old != new && old.is_some() {
            spawn_forever(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                self.trim_loaded();
            });
        }
    }

    /// Let go of chats nothing uses: not on screen, in a tab, running,
    /// waiting on you or with messages queued, beyond the last few shown (so
    /// going back to those is instant). A big chat holds hundreds of MB,
    /// given back now; it loads again when it's opened.
    pub fn trim_loaded(mut self) {
        let _m = crate::perf::mark("let go of unused chats");
        const KEEP_RECENT: usize = 4;
        let mut keep: HashSet<String> = HashSet::new();
        if let Some(id) = self.view.peek().session_id() {
            keep.insert(id.to_string());
        }
        if let Some(p) = self.panes.peek().as_ref() {
            keep.extend(p.chats());
        }
        keep.extend(self.tabs.peek().iter().filter_map(|t| t.view.session_id().map(String::from)));
        keep.extend(self.running.peek().keys().cloned());
        keep.extend(self.live.peek().keys().cloned());
        keep.extend(self.permissions.peek().iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k.clone()));
        keep.extend(self.queue.peek().iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k.clone()));
        {
            let ui = self.ui.peek();
            let mut recent = Vec::new();
            for v in ui.history.iter().rev() {
                if let Some(id) = v.session_id().filter(|id| !recent.iter().any(|r: &String| r == id)) {
                    recent.push(id.to_string());
                    if recent.len() >= KEEP_RECENT {
                        break;
                    }
                }
            }
            keep.extend(recent);
        }
        let gone: Vec<String> = self.open.peek().keys().filter(|id| !keep.contains(*id)).cloned().collect();
        for id in gone {
            let sig = self.open.write().remove(&id);
            // Nothing on screen reads it; its messages go now (the signal
            // itself, a few bytes, stays with the window).
            if let Some(mut sig) = sig {
                sig.write().messages = Vec::new();
            }
        }
    }

    /// Leave Settings for where you were before opening it (the newest
    /// view in the history that isn't a settings page), else New Agent.
    pub fn leave_settings(mut self) {
        let target = {
            let ui = self.ui.peek();
            let upto = ui.hist_pos.min(ui.history.len().saturating_sub(1));
            (0..=upto).rev().filter(|&i| i < ui.history.len()).find(|&i| !matches!(ui.history[i], View::Settings(_))).map(|i| (i, ui.history[i].clone()))
        };
        match target {
            Some((i, v)) if v.session_id().map_or(true, |id| self.store_has(id)) => {
                if let Some(id) = v.session_id() {
                    if !self.ensure_loaded(id) {
                        return self.new_agent();
                    }
                }
                if v.is_tab() {
                    self.ensure_tab(&v, false);
                }
                self.ui.write().hist_pos = i;
                self.set_view(v);
            }
            _ => self.new_agent(),
        }
    }

    /// Bring back where the window was when Lary closed: the chat shown
    /// (its side panel and browser with it), its tabs, the way back and
    /// forward, the sidebar and a prompt being edited. Only a chat opens
    /// again; any other page opens Home. The chat loads off the UI thread
    /// under the loading screen; one that can't be opened, or that Lary
    /// closed while opening last time, leaves Lary on Home saying so.
    pub fn restore_layout(mut self) {
        let Some(l) = crate::keep::layout() else { return self.booted() };
        let app = self;
        let exists = move |v: &View| v.session_id().map_or(true, |id| app.is_loaded(id) || store().exists(id));
        let last = l.view.clone().and_then(|v| v.session_id().map(String::from)).filter(|id| store().exists(id));
        let view = View::Home;
        let (mut history, mut pos) = (Vec::new(), 0);
        for (i, v) in l.history.into_iter().enumerate() {
            if !exists(&v) || history.last() == Some(&v) {
                continue;
            }
            history.push(v);
            if i <= l.hist_pos {
                pos = history.len() - 1;
            }
        }
        if history.get(pos) != Some(&view) {
            history.push(view.clone());
            pos = history.len() - 1;
        }
        {
            let mut ui = self.ui.write();
            ui.history = history;
            ui.hist_pos = pos;
            ui.sidebar_open = l.sidebar_open;
            ui.sidebar_query = l.sidebar_query;
            ui.expanded_sections = l.expanded;
            if l.models_agent.is_some() {
                ui.models_agent = l.models_agent;
            }
        }
        // Chats' tabs only (they load when shown).
        self.tabs.set(l.tabs.into_iter().filter(|t| t.view.session_id().is_some() && exists(&t.view)).collect());
        // A prompt edited before the chats kept their own edits.
        if let Some(mut ed) = l.editing.filter(|e| e.msg.is_some() && self.editing.peek().msg.is_none()) {
            let id = ed.msg.clone().unwrap_or_default();
            if let Some(chat) = self.chat_of_msg(&id) {
                ed.session = Some(chat);
                self.editing.set(ed);
            }
        }
        let Some(id) = last else { return self.booted() };
        let title = self.sessions.peek().iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_default();
        // Lary closed while it opened this chat last time: not again.
        if opening_marker().as_deref() == Some(id.as_str()) {
            let why = "Lary closed while opening it last time".to_string();
            {
                let mut ui = self.ui.write();
                ui.chat_issues.insert(id.clone(), why.clone());
                ui.startup_issue = Some((id, why));
            }
            set_opening_marker(None);
            return self.booted();
        }
        self.ui.write().boot_note = if title.is_empty() { "Opening your last chat…".into() } else { format!("Opening “{title}”…") };
        set_opening_marker(Some(&id));
        // The widgets as they were (or, from before them, the one chat side
        // by side): their chats that still exist.
        let panes = l.panes.clone().or_else(|| l.split.clone().filter(|s| *s != id).map(|s| Panes::Split { across: true, at: 0.5, a: Box::new(Panes::Chat(id.clone())), b: Box::new(Panes::Chat(s)) }));
        let panes = panes.and_then(|p| p.chats().iter().filter(|c| !store().exists(c)).fold(Some(p), |p, gone| p.and_then(|p| p.take(gone)))).filter(|p| p.count() > 1 && p.has(&id));
        let (id2, id3) = (id.clone(), id.clone());
        self.load_then(
            &id3,
            move |app| {
                app.navigate(View::Agent(id2.clone()));
                if let Some(p) = panes {
                    let others: Vec<String> = p.chats().into_iter().filter(|c| *c != id2).collect();
                    let mut app2 = app;
                    for c in &others {
                        app.ensure_loaded(c);
                    }
                    app2.panes.set(Some(p));
                }
                app.booted();
                // Opened and still running a while later: it's safe to
                // open again next time.
                spawn_forever(async move {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    if opening_marker().as_deref() == Some(id2.as_str()) {
                        set_opening_marker(None);
                    }
                });
            },
            move |mut app| {
                set_opening_marker(None);
                let why = app.ui.peek().chat_issues.get(&id).cloned().unwrap_or_default();
                if !why.is_empty() {
                    app.ui.write().startup_issue = Some((id, why));
                }
                app.booted();
            },
        );
    }

    /// Where the window is, for the next launch.
    pub fn layout(&self) -> crate::keep::Layout {
        let ui = self.ui.read();
        crate::keep::Layout {
            view: Some(self.view.read().clone()),
            tabs: self.tabs.read().clone(),
            split: None,
            panes: self.panes.read().clone(),
            history: ui.history.clone(),
            hist_pos: ui.hist_pos,
            sidebar_open: ui.sidebar_open,
            sidebar_query: ui.sidebar_query.clone(),
            expanded: ui.expanded_sections.clone(),
            models_agent: ui.models_agent.clone(),
            // Kept with its chat instead (see `EditState`).
            editing: None,
        }
    }

    fn store_has(&self, id: &str) -> bool {
        self.is_loaded(id) || store().exists(id)
    }

    pub fn can_go(&self, delta: isize) -> bool {
        let ui = self.ui.read();
        let target = ui.hist_pos as isize + delta;
        target >= 0 && (target as usize) < ui.history.len()
    }

    pub fn go(mut self, delta: isize) {
        // Sessions deleted since (here or by their agent) drop out of the
        // history instead of blocking the way back.
        let gone: Vec<String> = {
            let ui = self.ui.peek();
            ui.history.iter().filter_map(|v| v.session_id()).filter(|id| !self.is_loaded(id) && !store().exists(id)).map(String::from).collect()
        };
        for id in &gone {
            self.forget_session(id);
        }
        let target = {
            let ui = self.ui.read();
            let t = ui.hist_pos as isize + delta;
            if t < 0 || t as usize >= ui.history.len() {
                drop(ui);
                // Nothing left behind: back lands on a new agent.
                if delta < 0 && !matches!(*self.view.peek(), View::Home) {
                    self.navigate(View::Home);
                }
                return;
            }
            (t as usize, ui.history[t as usize].clone())
        };
        if let Some(id) = target.1.session_id() {
            if !self.ensure_loaded(id) {
                return;
            }
        }
        if target.1.is_tab() {
            self.ensure_tab(&target.1, false);
        }
        self.ui.write().hist_pos = target.0;
        self.set_view(target.1);
    }

    // ------------------------------------------------------------- editing prompts

    /// Edit a prompt (`Some((id, text))`) or stop editing (`None`). When the
    /// open edit has unsaved changes this asks first instead.
    pub fn request_edit(mut self, target: Option<EditTarget>) {
        let st = self.editing.peek().clone();
        let same = match (&st.msg, &target) {
            (Some(a), Some((b, _, _))) => a == b,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        // A prompt in another chat: this edit stays kept with its own chat.
        let other_chat = target.as_ref().is_some_and(|(id, _, _)| st.session.is_some() && self.chat_of_msg(id) != st.session);
        if other_chat {
            return self.start_edit(target);
        }
        if st.dirty() {
            self.editing.write().confirm = Some(target);
            document::eval("setTimeout(() => document.querySelector('.user-msg.editing')?.scrollIntoView({block: 'nearest'}), 20)");
            return;
        }
        self.set_edit(target);
    }

    /// Switch editing without asking: the edit open now is over.
    pub fn set_edit(self, target: Option<EditTarget>) {
        if let Some(chat) = self.editing.peek().session.clone() {
            crate::keep::set_value(&chat, "edit", &None::<EditState>);
        }
        self.start_edit(target);
    }

    /// Edit `target` (or nothing on screen), leaving any other chat's kept
    /// edit as it is.
    fn start_edit(mut self, target: Option<EditTarget>) {
        self.editing.set(match target {
            Some((id, text, atts)) => {
                // Its objects come back as objects, not the text the agent read.
                let (draft, mentions) = crate::ui::mentions::to_edit(&text, &self.sessions.peek());
                let session = self.chat_of_msg(&id);
                EditState { msg: Some(id), session, original: draft.clone(), draft, mentions, attachments: atts.clone(), original_attachments: atts, confirm: None }
            }
            None => EditState::default(),
        });
    }

    /// The open chat that has message `id`.
    fn chat_of_msg(&self, id: &str) -> Option<String> {
        self.open.peek().iter().find(|(_, s)| s.peek().messages.iter().any(|m| m.id == id)).map(|(k, _)| k.clone())
    }

    /// The chat on screen changed: an edit of a chat no longer shown stays
    /// kept with it, and the shown chat's kept edit comes back.
    fn swap_edit(mut self, shown: Option<&str>) {
        let beside = self.panes.peek().as_ref().map(|p| p.chats()).unwrap_or_default();
        let chat = self.editing.peek().session.clone();
        if chat.is_some() && chat.as_deref() != shown && !chat.as_ref().is_some_and(|c| beside.contains(c)) {
            self.editing.set(EditState::default());
        }
        let Some(n) = shown else { return };
        if self.editing.peek().msg.is_some() {
            return;
        }
        let Some(ed) = crate::keep::value::<Option<EditState>>(n, "edit").flatten() else { return };
        let id = ed.msg.clone().unwrap_or_default();
        if self.peek_session(n, |s| s.messages.iter().any(|m| m.id == id)).unwrap_or(false) {
            self.editing.set(EditState { session: Some(n.to_string()), ..ed });
        } else {
            crate::keep::set_value(n, "edit", &None::<EditState>);
        }
    }

    // ------------------------------------------------------------- tabs

    /// Make sure a subagent tab shows `v`: an existing tab is reused,
    /// otherwise the session's preview tab is replaced (or one is added).
    pub fn ensure_tab(mut self, v: &View, keep: bool) {
        let View::Subagent { session, .. } = v else { return };
        let mut tabs = self.tabs.write();
        if let Some(t) = tabs.iter_mut().find(|t| &t.view == v) {
            if keep {
                t.preview = false;
            }
            return;
        }
        let tab = ChatTab { view: v.clone(), preview: !keep };
        if !keep {
            if let Some(p) = tabs.iter().position(|t| t.preview && t.view.session_id() == Some(session)) {
                tabs[p] = tab;
                return;
            }
        }
        tabs.push(tab);
    }

    /// The tabs of the window: the session's own tab, then its subagents.
    pub fn window_tabs(&self) -> Vec<ChatTab> {
        let view = self.view.read().clone();
        let Some(session) = view.session_id().map(str::to_string) else { return Vec::new() };
        let mut out = vec![ChatTab { view: View::Agent(session.clone()), preview: false }];
        out.extend(self.tabs.read().iter().filter(|t| t.view.session_id() == Some(session.as_str())).cloned());
        out
    }

    /// Turn a preview tab into a regular one.
    pub fn keep_tab(mut self, v: &View) {
        if let Some(t) = self.tabs.write().iter_mut().find(|t| &t.view == v) {
            t.preview = false;
        }
    }


    /// Open a subagent's transcript in a tab.
    pub fn open_subagent(self, session_id: &str, tool_id: &str) {
        if !self.ensure_loaded(session_id) {
            return;
        }
        self.navigate(View::Subagent { session: session_id.to_string(), tool: tool_id.to_string() });
    }

    /// Close a subagent tab. The session's own tab stays.
    pub fn close_tab(mut self, v: &View) {
        let View::Subagent { session, .. } = v else { return };
        let next = {
            let mut tabs = self.tabs.write();
            let Some(i) = tabs.iter().position(|t| &t.view == v) else { return };
            tabs.remove(i);
            if *self.view.peek() != *v {
                return;
            }
            let same: Vec<&ChatTab> = tabs.iter().filter(|t| t.view.session_id() == Some(session.as_str())).collect();
            let at = tabs[..i].iter().filter(|t| t.view.session_id() == Some(session.as_str())).count();
            same.get(at).or_else(|| at.checked_sub(1).and_then(|j| same.get(j))).map(|t| t.view.clone())
        };
        self.navigate(next.unwrap_or_else(|| View::Agent(session.clone())));
    }

    /// Close the session's subagent tabs other than `v` ("others"), after
    /// it ("right") or all of them ("all").
    pub fn close_tabs(mut self, v: &View, which: &str) {
        let Some(session) = v.session_id().map(str::to_string) else { return };
        {
            let mut tabs = self.tabs.write();
            let mine = |t: &ChatTab| t.view.session_id() == Some(session.as_str());
            let keep_until = match v {
                View::Agent(_) => None,
                _ => tabs.iter().filter(|t| mine(t)).position(|t| &t.view == v),
            };
            let mut seen = 0usize;
            tabs.retain(|t| {
                if !mine(t) {
                    return true;
                }
                let idx = seen;
                seen += 1;
                match which {
                    "right" => keep_until.map(|k| idx <= k).unwrap_or(false),
                    "all" => false,
                    _ => &t.view == v,
                }
            });
        }
        let cur = self.view.peek().clone();
        if matches!(cur, View::Subagent { .. }) && cur.session_id() == Some(session.as_str()) && !self.tabs.peek().iter().any(|t| t.view == cur) {
            self.navigate(View::Agent(session));
        }
    }

    /// A session that no longer exists: out of the sidebar, the tabs and
    /// the back / forward history.
    fn forget_session(mut self, id: &str) {
        self.open.write().remove(id);
        self.forget_tabs(id);
        self.sessions.write().retain(|s| s.id != id);
        let mut ui = self.ui.write();
        let (history, pos) = without_session(std::mem::take(&mut ui.history), ui.hist_pos, id);
        ui.history = history;
        ui.hist_pos = pos;
    }

    /// Drop tabs (and the widget) of a session that was deleted or archived.
    fn forget_tabs(mut self, id: &str) {
        self.tabs.write().retain(|t| t.view.session_id() != Some(id));
        if self.panes.peek().as_ref().is_some_and(|p| p.has(id)) {
            self.close_pane(id);
        }
    }

    /// Split widget `key` (a chat, or a place to choose one; with none yet,
    /// the chat shown) across or down: a place to choose a chat beside it.
    pub fn split_pane(mut self, key: Option<&str>, across: bool) {
        let Some(cur) = self.current_id() else { return };
        let mut p = self.panes.peek().clone().unwrap_or(Panes::Chat(cur.clone()));
        if p.count() >= MAX_PANES {
            return self.toast(format!("The chat area holds {MAX_PANES} chats at most"));
        }
        let key = key.map(String::from).unwrap_or(cur);
        let pick = Panes::Pick(rand_id());
        let at_leaf = match key.strip_prefix("pick:") {
            Some(n) => Panes::Pick(n.parse().unwrap_or(0)),
            None => Panes::Chat(key.clone()),
        };
        if p.put(&key, Panes::Split { across, at: 0.5, a: Box::new(at_leaf), b: Box::new(pick) }) {
            self.panes.set(Some(p));
        }
    }

    /// Widget `key` closed: the rest fill its room; with one left, it's the
    /// chat shown alone. A chat closed in focus hands focus to another.
    pub fn close_pane(mut self, key: &str) {
        let Some(p) = self.panes.peek().clone() else { return };
        if self.ui.peek().pane_focus.as_deref() == Some(key) {
            self.ui.write().pane_focus = None;
        }
        let rest = p.take(key);
        let left = rest.as_ref().map(|r| r.chats()).unwrap_or_default();
        self.panes.set(rest.filter(|r| r.count() > 1));
        if self.current_id().as_deref() == Some(key) {
            if let Some(next) = left.first() {
                self.navigate(View::Agent(next.clone()));
            }
        }
    }

    /// A place to choose a chat gets chat `id` (focused).
    pub fn fill_pane(mut self, key: &str, id: &str) {
        if !self.ensure_loaded(id) {
            return;
        }
        let Some(mut p) = self.panes.peek().clone() else { return };
        // A chat already in a widget moves here.
        if p.has(id) {
            p = match p.take(id) {
                Some(p) => p,
                None => return,
            };
        }
        if p.put(key, Panes::Chat(id.to_string())) {
            self.ui.write().pane_focus = None;
            self.panes.set(Some(p));
            self.navigate(View::Agent(id.to_string()));
        }
    }

    /// An empty widget in focus (pressed): the chats greyed, the sidebar's
    /// next chat going into it.
    pub fn focus_pick(mut self, key: &str) {
        if self.panes.peek().as_ref().is_some_and(|p| p.has(key)) && self.ui.peek().pane_focus.as_deref() != Some(key) {
            self.ui.write().pane_focus = Some(key.to_string());
        }
    }

    /// Widget `key` and the other side of its split change places.
    pub fn swap_pane(mut self, key: &str) {
        let Some(mut p) = self.panes.peek().clone() else { return };
        if p.swap(key) {
            self.panes.set(Some(p));
        }
    }

    /// A split resized (by its line): its first side's share.
    pub fn size_pane(mut self, path: &str, at: f64) {
        let Some(mut p) = self.panes.peek().clone() else { return };
        p.set_at(path, at);
        self.panes.set(Some(p));
    }

    /// Show `id` side by side with the current session (beside the chat in
    /// focus; with the area full, in its place).
    pub fn open_split(mut self, id: &str) {
        if !self.ensure_loaded(id) {
            return;
        }
        let Some(cur) = self.current_id() else { return self.open_session(id) };
        if cur == id || self.panes.peek().as_ref().is_some_and(|p| p.has(id)) {
            return;
        }
        let mut p = self.panes.peek().clone().unwrap_or(Panes::Chat(cur.clone()));
        let with = if p.count() >= MAX_PANES { Panes::Chat(id.to_string()) } else { Panes::Split { across: true, at: 0.5, a: Box::new(Panes::Chat(cur.clone())), b: Box::new(Panes::Chat(id.to_string())) } };
        if p.put(&cur, with) {
            self.panes.set(Some(p));
        }
    }

    /// Show `id` side by side, on the left: the open session moves right.
    pub fn open_split_left(mut self, id: &str) {
        if !self.ensure_loaded(id) {
            return;
        }
        let Some(cur) = self.current_id() else { return self.open_session(id) };
        if cur == id || self.panes.peek().as_ref().is_some_and(|p| p.has(id)) {
            return;
        }
        let mut p = self.panes.peek().clone().unwrap_or(Panes::Chat(cur.clone()));
        if p.count() >= MAX_PANES {
            return self.toast(format!("The chat area holds {MAX_PANES} chats at most"));
        }
        if p.put(&cur, Panes::Split { across: true, at: 0.5, a: Box::new(Panes::Chat(id.to_string())), b: Box::new(Panes::Chat(cur.clone())) }) {
            self.panes.set(Some(p));
            self.navigate(View::Agent(id.to_string()));
        }
    }

    pub fn new_agent(mut self) {
        self.navigate(View::Home);
        self.ui.write().focus_composer += 1;
    }

    pub fn open_settings(self, tab: SettingsTab) {
        self.navigate(View::Settings(tab));
    }

    /// Settings → Harnesses: one harness's page (its accounts, models and
    /// how it runs), or the list of them with `None`.
    pub fn open_models(mut self, agent: Option<AgentKind>) {
        self.ui.write().models_agent = agent;
        self.navigate(View::Settings(SettingsTab::Agents));
    }

    /// Make sure a session is loaded into memory.
    pub fn ensure_loaded(self, id: &str) -> bool {
        if self.is_loaded(id) {
            return true;
        }
        match store().load(id) {
            Ok(s) => {
                self.put_session(s);
                true
            }
            Err(_) if !store().exists(id) => {
                self.forget_session(id);
                self.toast("That session no longer exists");
                false
            }
            Err(e) => {
                self.toast_err(format!("Could not open session: {e}"));
                false
            }
        }
    }

    /// Show a session in the window. Big sessions load off the UI thread so
    /// the window never freezes.
    pub fn open_session(self, id: &str) {
        let id2 = id.to_string();
        self.load_then(id, move |app| app.show_session(&id2), |_| {});
    }

    /// Load chat `id` off the UI thread, then `then`. Meanwhile the chat
    /// area is greyed and the rest of the window keeps working; opening
    /// another chat replaces this one. A chat that can't be opened leaves
    /// the window where it was, says why and gets a badge (`failed` runs).
    pub fn load_then(mut self, id: &str, then: impl FnOnce(App) + 'static, failed: impl FnOnce(App) + 'static) {
        if self.is_loaded(id) {
            return then(self);
        }
        let id = id.to_string();
        self.ui.write().opening = Some(id.clone());
        spawn_forever(async move {
            let id2 = id.clone();
            let r = tokio::task::spawn_blocking(move || store().load(&id2)).await;
            // Still the one asked for (not replaced by another since).
            let current = self.ui.peek().opening.as_deref() == Some(id.as_str());
            if current {
                self.ui.write().opening = None;
            }
            let why = match r {
                Ok(Ok(s)) => {
                    if !self.is_loaded(&id) {
                        self.put_session(s);
                    }
                    if self.ui.peek().chat_issues.contains_key(&id) {
                        self.ui.write().chat_issues.remove(&id);
                    }
                    if current {
                        then(self);
                    }
                    return;
                }
                Ok(Err(_)) if !store().exists(&id) => {
                    self.forget_session(&id);
                    self.toast("That chat no longer exists");
                    return failed(self);
                }
                // (`{e}`: the reason once, not again with its cause.)
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            self.chat_failed(&id, why);
            failed(self);
        });
    }

    /// A chat that couldn't be opened: why, in a toast and on its row.
    pub fn chat_failed(mut self, id: &str, why: String) {
        let title = self.sessions.peek().iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_else(|| "this chat".into());
        self.ui.write().chat_issues.insert(id.to_string(), why.clone());
        self.toast_err(format!("Couldn't open “{title}”: {why}"));
    }

    /// The window is ready: the loading screen goes (after a moment at
    /// least, so it doesn't flash).
    pub fn booted(mut self) {
        let shown = boot_at().elapsed();
        let wait = Duration::from_millis(700).saturating_sub(shown);
        spawn_forever(async move {
            tokio::time::sleep(wait).await;
            self.ui.write().booting = false;
        });
    }

    fn show_session(mut self, id: &str) {
        // Split into widgets: a chat in one is focused; another takes the
        // place of the chat in focus.
        let (panes, cur) = (self.panes.peek().clone(), self.current_id());
        let pick = self.ui.write().pane_focus.take().filter(|k| panes.as_ref().is_some_and(|p| p.has(k)));
        if let Some(k) = pick.filter(|_| !panes.as_ref().is_some_and(|p| p.has(id))) {
            return self.fill_pane(&k, id);
        }
        if let (Some(mut p), Some(cur)) = (panes, cur) {
            if !p.has(id) && p.put(&cur, Panes::Chat(id.to_string())) {
                self.panes.set(Some(p));
            }
        }
        self.navigate(View::Agent(id.to_string()));
        let unread = self.peek_session(id, |s| s.unread).unwrap_or(false);
        if unread {
            self.update_session(id, |s| s.unread = false);
        }
        self.ui.write().focus_composer += 1;
    }

    /// Mutate a session, persist it and refresh the sidebar.
    pub fn update_session(self, id: &str, f: impl FnOnce(&mut Session)) {
        if !self.ensure_loaded(id) {
            return;
        }
        let Some(snapshot) = self.mutate_session(id, |s| {
            f(s);
            s.clone()
        }) else {
            return;
        };
        self.save_session(&snapshot);
    }

    // ------------------------------------------------------------- running agents

    /// Send a prompt. `session_id == None` starts a new agent from the draft.
    pub fn send(self, session_id: Option<String>, text: String, attachments: Vec<Part>) {
        self.send_with(session_id, text, attachments, None);
    }

    /// [`App::send`], opening the reply with `notice` (what happened to the
    /// agent's own session, say).
    fn send_with(self, session_id: Option<String>, text: String, attachments: Vec<Part>, notice: Option<String>) {
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        let id = match session_id {
            Some(id) => {
                // The reply is done and only background work (commands,
                // subagents) runs: the agent is free, so it takes the
                // message now, whatever a busy agent would do with it.
                // Set to another account or model since its agent started:
                // the message isn't for that process (it would run as the
                // old account, on the old model). It waits in the queue and
                // goes out as a new turn, as the chat is set now: once the
                // reply being written is done, or now if the agent only
                // keeps background work.
                if let Some(moved) = self.moved(&id).filter(|_| self.is_running(&id)) {
                    let writing = self.replying(&id);
                    let mut app = self;
                    app.queue.write().entry(id.clone()).or_default().push(Queued { id: rand_id(), text, attachments });
                    if writing {
                        self.toast(self.queued_words(&id, moved));
                    } else {
                        self.end_for_next(&id);
                    }
                    return;
                }
                if self.is_running(&id) && !self.replying(&id) {
                    self.send_into_turn(&id, Queued { id: rand_id(), text, attachments });
                    return;
                }
                if self.is_running(&id) {
                    let how = self.config.read().settings.busy_send;
                    self.send_while_busy(&id, text, attachments, how);
                    return;
                }
                if !self.ensure_loaded(&id) {
                    return;
                }
                if self.running_elsewhere(&id) {
                    let agent = self.peek_session(&id, |s| s.agent.display_name()).unwrap_or_default();
                    self.toast(format!("This chat is running in {agent} right now. Reply there, or send once it finishes."));
                    return;
                }
                id
            }
            None => match self.create_session_from_draft() {
                Ok(id) => id,
                Err(e) => {
                    self.toast_err(e.to_string());
                    return;
                }
            },
        };

        let mut msg = Message::user_text(text);
        msg.parts.extend(attachments);
        let Some((agent, model, account)) = self.mutate_session(&id, |s| {
            s.push(msg);
            s.auto_title();
            s.archived = false;
            // Continued here: Lary's own, in either mode.
            s.origin.managed = true;
            (s.agent.clone(), s.model.clone(), s.account_id.clone())
        }) else {
            return;
        };
        // A session shown side by side keeps its place; otherwise show it.
        if !self.panes.peek().as_ref().is_some_and(|p| p.has(&id)) {
            self.navigate(View::Agent(id.clone()));
        }
        // Lary's own copy of the harness, fetched the first time it's needed.
        if lary_agents::request::uses_lary_copy(&self.config.peek(), &agent) && lary_agents::runtime::program(&agent).is_none() {
            self.toast(format!("Getting Lary's copy of {}…", agent.display_name()));
            let app = self;
            spawn_forever(async move {
                // On failure the turn still starts and says why it can't run.
                let _ = crate::agent_versions::fetch_lary_copy(app, agent.clone()).await;
                app.begin_turn(id, agent, model, account, notice);
            });
            return;
        }
        self.begin_turn(id, agent, model, account, notice);
    }

    /// Build a turn's request and start the agent on it.
    fn begin_turn(mut self, id: String, agent: AgentKind, model: Option<String>, account: Option<String>, notice: Option<String>) {
        let cfg = self.config.read().clone();
        // A chat runs as one account: the one it's set to or, with none
        // picked yet, the default of this moment, which is its own from
        // here on. Changing the default later (or what another chat runs
        // as) doesn't move a chat that has run. (Lary Chat's account is in
        // its model.)
        let account = if agent == AgentKind::Chat { account } else { cfg.account_for(&agent, account.as_deref()).map(|a| a.id.clone()) };
        if agent != AgentKind::Chat && self.peek_session(&id, |s| s.account_id != account).unwrap_or(false) {
            self.mutate_session(&id, |s| s.account_id = account.clone());
        }
        let request = self.peek_session(&id, |s| lary_agents::build_request(&cfg, s, &agent)).expect("loaded");
        let mut recorder = self.mutate_session(&id, |s| TurnRecorder::begin(s, agent.clone(), model, account.clone())).expect("loaded");
        // A reply that ran another model than the one asked for says so.
        if let Ok(r) = &request {
            recorder.asking(r.model.clone());
        }
        if let Some(text) = notice {
            self.mutate_session(&id, |s| recorder.apply(s, &AgentEvent::Notice { text }));
        }
        match request {
            Ok(req) => {
                if let Some(h) = &req.handoff {
                    tracing::info!("handing {} chars of context to {}", h.len(), agent.display_name());
                }
                let handle = lary_agents::start_turn(req);
                self.running.write().insert(id.clone(), handle.control.clone());
                if let Some(setup) = self.peek_session(&id, Setup::of) {
                    RUNNING_AS.write().insert(id.clone(), setup);
                }
                self.persist(&id);
                self.drive(id, handle, recorder);
            }
            Err(e) => {
                let snap = self.mutate_session(&id, |s| {
                    recorder.apply(s, &AgentEvent::Error { message: e.to_string() });
                    recorder.finish(s, false);
                    s.clone()
                });
                if let Some(snap) = snap {
                    self.save_session(&snap);
                }
            }
        }
    }

    fn persist(self, id: &str) {
        self.save_loaded(id);
    }

    fn drive(self, id: String, mut handle: TurnHandle, mut rec: TurnRecorder) {
        let mut app = self;
        // Our agent writes the native session too: keep live sync off it.
        crate::live::mark_busy(&id);
        spawn_forever(async move {
            let mut last_save = Instant::now();
            let mut last_row = Instant::now();
            let mut done = false;
            // The agent used the browser this turn (the tab opened once).
            let mut browsing = false;
            // The reply rests (its answer given, background work going on)
            // and hasn't gone on since.
            let mut at_rest = false;
            let Some(mut sig) = app.open.peek().get(&id).copied() else {
                app.running.write().remove(&id);
                RUNNING_AS.write().remove(&id);
                crate::live::mark_idle(&id);
                return;
            };
            // Changes not on disk yet.
            let mut dirty = false;
            loop {
                // What came since the last save is written once things go
                // quiet for a moment, not only when more comes (a reply done
                // while background work runs can be the last for a long time).
                let first = if dirty {
                    match tokio::time::timeout(Duration::from_secs(2), handle.events.recv()).await {
                        Ok(Some(e)) => e,
                        Ok(None) => break,
                        Err(_) => {
                            // (A big chat's save is spaced: see `save_every`.)
                            if last_save.elapsed() >= save_every(&id).min(Duration::from_secs(20)) {
                                save_async(sig.peek().clone());
                                last_save = Instant::now();
                                dirty = false;
                            }
                            continue;
                        }
                    }
                } else {
                    match handle.events.recv().await {
                        Some(e) => e,
                        None => break,
                    }
                };
                let mut batch = vec![first];
                while let Ok(e) = handle.events.try_recv() {
                    batch.push(e);
                }
                let mut snapshot = None;
                // Whether the agent is writing (false) or finished its reply
                // with background work still running (true).
                let mut idle = None;
                // The reply's turn ended with only background work left:
                // the agent takes the next queued message now.
                let mut resting = false;
                // The reply came to rest in this batch (whatever came after).
                let mut rested = false;
                // The agent wrote or did something in this batch.
                let mut went_on = false;
                {
                    let _m = crate::perf::mark("agent events: one batch");
                    let mut s = sig.write();
                    let s = &mut *s;
                    for e in &batch {
                        match e {
                            AgentEvent::Idle => idle = Some(true),
                            AgentEvent::Waiting => {
                                idle = Some(true);
                                resting = true;
                                rested = true;
                            }
                            AgentEvent::TextDelta { .. }
                            | AgentEvent::Text { .. }
                            | AgentEvent::ReasoningDelta { .. }
                            | AgentEvent::Reasoning { .. }
                            | AgentEvent::ToolStart { .. }
                            | AgentEvent::Plan { .. }
                            | AgentEvent::Steered { .. }
                            | AgentEvent::Error { .. } => {
                                idle = Some(false);
                                resting = false;
                                went_on = true;
                            }
                            _ => {}
                        }
                        match e {
                            // The agent's browser opens as a tab of the side
                            // panel when its chat is the one shown.
                            AgentEvent::ToolStart { tool } if !browsing && is_browser_tool(tool) => {
                                browsing = true;
                                if app.current_id().as_deref() == Some(id.as_str()) {
                                    app.ui.write().open_panel(RightTab::Browser, true);
                                }
                            }
                            AgentEvent::Permission { request } => {
                                idle = Some(false);
                                app.permissions.write().entry(id.clone()).or_default().push(request.clone());
                                crate::notify::ask_event(&s.title, app.current_id().as_deref() == Some(id.as_str()));
                            }
                            AgentEvent::Steered { text, .. } => {
                                if let Some(v) = app.steering.write().get_mut(&id) {
                                    if let Some(i) = v.iter().position(|q| &q.text == text) {
                                        v.remove(i);
                                    }
                                }
                            }
                            AgentEvent::Unsteered { key, taken_back } => {
                                app.ui.write().unsteering.remove(key);
                                if *taken_back {
                                    let item = app.steering.write().get_mut(&id).and_then(|v| v.iter().position(|q| q.id == *key).map(|i| v.remove(i)));
                                    if let Some(item) = item {
                                        let mut ui = app.ui.write();
                                        ui.restore_inbox.push((id.clone(), item));
                                        ui.focus_composer += 1;
                                    }
                                } else {
                                    app.toast(format!("{} had already read that message, so it stays in the chat", s.agent.display_name()));
                                }
                            }
                            AgentEvent::PermissionClosed { id: rid } => {
                                if let Some(v) = app.permissions.write().get_mut(&id) {
                                    v.retain(|r| &r.id != rid);
                                }
                            }
                            AgentEvent::NativeSession { id: native, .. } => {
                                // A session imported from this very native
                                // session keeps syncing from it (the agent
                                // writes Lary's turn there too); any other
                                // native session is this one's own.
                                if s.origin.native_id.as_deref() != Some(native.as_str()) {
                                    store().set_import_record(&import_key(&rec.agent, native), ImportRecord::linked(&id));
                                    store().flush_imports();
                                }
                            }
                            AgentEvent::Log { line } => tracing::debug!("[{}] {line}", rec.agent.id()),
                            AgentEvent::RateLimit { window, used_pct, resets_at } => {
                                // The limits of the account this agent was
                                // started as: the chat may have been set
                                // to another one since, and that one's
                                // numbers aren't these.
                                crate::ui::usage::observe_limit(&rec.agent, rec.account_id.as_deref(), window, *used_pct, *resets_at);
                            }
                            AgentEvent::Done { .. } => done = true,
                            _ => {}
                        }
                        rec.apply(s, e);
                    }
                    // Pictures that came in (an agent's screenshots) go to
                    // files of their own at once: the chat stays light while
                    // it runs.
                    if let Some(last) = s.messages.last_mut() {
                        store().move_media_out(std::slice::from_mut(last));
                    }
                    // When the reply ended (it may rest a long while on
                    // background work): "Worked for" counts to here.
                    if let Some(m) = s.messages.iter().rev().find(|m| m.role == Role::Assistant) {
                        let key = format!("ended:{}", m.id);
                        // (Its subagents working on isn't the reply going
                        // on; a reply that goes on rests again later, or
                        // ends, and then it counts to its end.)
                        if rested {
                            s.extra.insert(key, serde_json::Value::String(chrono::Utc::now().to_rfc3339()));
                        } else if done && s.extra.contains_key(&key) {
                            s.extra.remove(&key);
                        }
                        // Each time it rests and goes on again: one more
                        // "Worked for" in the turn (see `TurnView`).
                        let (mid, len) = (m.id.clone(), m.parts.len());
                        let now = chrono::Utc::now().to_rfc3339();
                        let rkey = format!("rounds:{mid}");
                        let mut rounds: Vec<Round> = s.extra.get(&rkey).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
                        let before = rounds.clone();
                        if at_rest && went_on {
                            // Gone on again (a message, or its own report on
                            // finished work).
                            if let Some(r) = rounds.last_mut().filter(|r| r.resumed.is_none()) {
                                r.resumed = Some(now.clone());
                            }
                            at_rest = false;
                        }
                        if rested && resting {
                            match rounds.last_mut() {
                                // Rested again with nothing new: the same rest.
                                Some(r) if r.at == len => {}
                                _ => rounds.push(Round { at: len, rested: now, resumed: None }),
                            }
                            at_rest = true;
                        }
                        if rounds != before {
                            s.extra.insert(rkey, serde_json::to_value(&rounds).unwrap_or_default());
                        }
                    }
                    // Save every few seconds and refresh the sidebar row a few
                    // times a second (never per token), and as the agent
                    // rests. A chat that takes long to write (hundreds of MB)
                    // is written less often, so saving never takes more than
                    // a few percent of the time it runs.
                    let every = save_every(&id);
                    if done || (idle == Some(true) && last_save.elapsed() > every.min(Duration::from_secs(10))) || last_save.elapsed() > every {
                        let _m = crate::perf::mark("save: copy the chat");
                        save_async(s.clone());
                        last_save = Instant::now();
                        dirty = false;
                    } else {
                        dirty = true;
                    }
                    if last_row.elapsed() > Duration::from_millis(400) {
                        let _m = crate::perf::mark("sidebar row of a running chat");
                        snapshot = Some(s.summary());
                        last_row = Instant::now();
                    }
                }
                let waits = sig.peek().messages.last().is_some_and(waits_on_subagents);
                if waits != app.delegating.peek().contains(&id) {
                    if waits {
                        app.delegating.write().insert(id.clone());
                    } else {
                        app.delegating.write().remove(&id);
                    }
                }
                if let Some(v) = idle.filter(|v| *v != app.idle.peek().contains(&id)) {
                    if v {
                        app.idle.write().insert(id.clone());
                    } else {
                        app.idle.write().remove(&id);
                    }
                }
                if done {
                    break;
                }
                // After the user's own stop the queue waits, as when a turn
                // ends.
                if resting {
                    crate::ui::usage::turn_ended();
                }
                if resting && app.stopping.write().remove(&id) != Some(false) {
                    if app.moved(&id).is_some() {
                        // Set to another account or model while this agent
                        // ran: the next queued message is a new turn as the
                        // chat is set now, which this process (and the
                        // background work it keeps) ends for.
                        if app.queue.peek().get(&id).is_some_and(|q| !q.is_empty()) {
                            app.end_for_next(&id);
                        }
                    } else if let Some(n) = app.take_queued(&id) {
                        app.send_into_turn(&id, n);
                    }
                }
                if let Some(sum) = snapshot {
                    let mut list = app.sessions.write();
                    if let Some(i) = list.iter().position(|x| x.id == sum.id) {
                        list[i] = sum;
                    }
                }
                // Coalesce bursts of events into one render per frame.
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            let is_current = app.current_id().as_deref() == Some(id.as_str()) || app.panes.peek().as_ref().is_some_and(|p| p.has(&id));
            let title = app.mutate_session(&id, |s| {
                if !rec.finished {
                    rec.finish(s, false);
                }
                // Stopped (or failed) before the agent finished: the turn
                // stays open in the transcript, its steps in order, rather
                // than folded under "Worked for" as a finished one is.
                if let Some(m) = s.messages.iter().rev().take_while(|m| m.role != Role::User).find(|m| m.role == Role::Assistant) {
                    let mid = m.id.clone();
                    if !rec.ok {
                        s.extra.insert(format!("stopped:{mid}"), serde_json::Value::Bool(true));
                    }
                    // "Worked for" counts to here, not to the next prompt.
                    s.extra.entry(format!("ended:{mid}")).or_insert_with(|| serde_json::Value::String(chrono::Utc::now().to_rfc3339()));
                }
                if is_current {
                    s.unread = false;
                }
                (s.title.clone(), s.status, s.clone())
            });
            let title = title.map(|(t, st, snap)| {
                app.save_session(&snap);
                (t, st)
            });
            app.running.write().remove(&id);
            RUNNING_AS.write().remove(&id);
            app.permissions.write().remove(&id);
            // What the turn used shows in the plan's limits soon.
            crate::ui::usage::turn_ended();
            if app.idle.peek().contains(&id) {
                app.idle.write().remove(&id);
            }
            if app.delegating.peek().contains(&id) {
                app.delegating.write().remove(&id);
            }
            crate::live::mark_idle(&id);
            if let Some((t, st)) = &title {
                let ok = *st != SessionStatus::Error;
                let what = if ok { "is ready for review" } else { "failed" };
                crate::notify::agent_event(t, &format!("{t} {what}"), ok, app.current_id().as_deref() == Some(id.as_str()));
            }
            // Messages sent into the turn that it never took in go first in
            // the queue.
            let untaken = app.steering.write().remove(&id).unwrap_or_default();
            if !untaken.is_empty() {
                let mut q = app.queue.write();
                let v = q.entry(id.clone()).or_default();
                for (i, m) in untaken.into_iter().enumerate() {
                    v.insert(i, m);
                }
            }
            // After the user's own stop the queue waits, unless the stop was
            // to send the first queued message now.
            let stopped = app.stopping.write().remove(&id);
            if stopped == Some(false) {
                return;
            }
            // Send the next queued follow-up, if any.
            if let Some(n) = app.take_queued(&id) {
                app.send(Some(id.clone()), n.text, n.attachments);
                return;
            }
            if let Some((title, status)) = title {
                if app.current_id().as_deref() != Some(id.as_str()) {
                    match status {
                        SessionStatus::Error => app.toast_err(format!("“{title}” failed")),
                        _ => app.toast(format!("“{title}” is ready for review")),
                    }
                }
            }
        });
    }

    /// The first queued follow-up, taken out of the queue.
    fn take_queued(mut self, id: &str) -> Option<Queued> {
        let mut q = self.queue.write();
        let n = q.get_mut(id).and_then(|v| if v.is_empty() { None } else { Some(v.remove(0)) });
        if q.get(id).map(|v| v.is_empty()).unwrap_or(false) {
            q.remove(id);
        }
        n
    }

    /// The chat was set to another account or model since its running
    /// agent started: that process still runs as it started (which of the
    /// two; `None`: as the chat is set, or nothing is running).
    pub fn moved(&self, id: &str) -> Option<Moved> {
        let started = RUNNING_AS.peek().get(id).cloned()?;
        let now = self.peek_session(id, Setup::of)?;
        started.moved(&now)
    }

    /// What a message queued for that reason is told.
    fn queued_words(&self, id: &str, moved: Moved) -> String {
        match moved {
            Moved::Account => format!("Queued: it goes out as “{}” once this reply is done", self.account_label(id)),
            Moved::Model => "Queued: it goes out with the model you picked once this reply is done".to_string(),
        }
    }

    /// A choice in the model card (model, effort, speed, Ultracode, the
    /// harness) made while the chat's agent runs: said once, when the chat
    /// first differs from what that agent started with (`was`: how it
    /// differed before the change).
    fn changed_while_running(self, id: &str, was: Option<Moved>) {
        if was.is_none() && self.moved(id) == Some(Moved::Model) {
            self.toast("What's running now goes on with the model it started with. Your pick takes over with the next message");
        }
    }

    /// The name of the account a chat is set to.
    fn account_label(&self, id: &str) -> String {
        let cfg = self.config.peek();
        self.peek_session(id, |s| cfg.account_for(&s.agent, s.account_id.as_deref()).map(|a| a.label.clone())).flatten().unwrap_or_default()
    }

    /// End the running agent so that the first queued message starts a new
    /// turn (as the account the chat is set to now).
    fn end_for_next(mut self, id: &str) {
        if let Some(c) = self.running.read().get(id) {
            self.stopping.write().insert(id.to_string(), true);
            c.cancel();
        }
    }

    /// A message for a turn whose reply is done while its background work
    /// runs: the agent takes it now, as a turn of its own in that process
    /// (a new process would leave the work behind).
    fn send_into_turn(mut self, id: &str, item: Queued) {
        if let Some(c) = self.running.read().get(id) {
            c.steer(item.text.clone(), item.attachments.clone(), false, item.id);
        }
        self.steering.write().entry(id.to_string()).or_default().push(item);
        self.idle.write().remove(id);
    }

    /// Write every running chat as it is now: Lary is closing, and the
    /// agents' latest words can't wait for the next save.
    pub fn save_running(&self) {
        let ids: Vec<String> = self.running.peek().keys().cloned().collect();
        let open = self.open.peek();
        for id in ids {
            if let Some(sig) = open.get(&id) {
                save_async(sig.peek().clone());
            }
        }
    }

    /// Stop the agent and everything it runs.
    pub fn stop(mut self, id: &str) {
        if let Some(c) = self.running.read().get(id) {
            self.stopping.write().entry(id.to_string()).or_insert(false);
            c.cancel();
        }
    }

    /// The running agent can stop one of its tasks alone (a subagent, a
    /// background command): Claude Code can.
    pub fn can_stop_tasks(&self, id: &str) -> bool {
        self.is_running(id) && self.peek_session(id, |s| s.agent == AgentKind::ClaudeCode).unwrap_or(false)
    }

    /// Stop one task the agent runs: the work tool call `tool_id` started
    /// (`description`: what the call said it does).
    pub fn stop_task(self, id: &str, tool_id: &str, description: Option<String>) {
        if let Some(c) = self.running.read().get(id) {
            c.stop_task(tool_id.to_string(), description);
        }
    }

    /// Stop the agent's reply; background work it runs keeps going where
    /// the agent can keep it (Claude Code).
    pub fn stop_reply(mut self, id: &str) {
        if !self.generating(id) {
            return;
        }
        if let Some(c) = self.running.read().get(id) {
            self.stopping.write().entry(id.to_string()).or_insert(false);
            c.interrupt();
        }
    }

    /// A message for a session whose agent is working: into the turn, into
    /// the queue, or sent now after stopping the agent.
    pub fn send_while_busy(mut self, id: &str, text: String, attachments: Vec<Part>, how: BusySend) {
        let agent = self.peek_session(id, |s| s.agent.clone()).unwrap_or(AgentKind::ClaudeCode);
        let steerable = lary_agents::can_steer(&agent, &self.config.read());
        let item = Queued { id: rand_id(), text, attachments };
        // Never into a process that runs as another account or model than
        // the chat's (see `send_with`): queued, for a new turn.
        if let Some(moved) = self.moved(id) {
            self.queue.write().entry(id.to_string()).or_default().push(item);
            if how == BusySend::Interrupt {
                self.end_for_next(id);
            } else {
                self.toast(self.queued_words(id, moved));
            }
            return;
        }
        match how {
            BusySend::Steer | BusySend::Interrupt if steerable => {
                if let Some(c) = self.running.read().get(id) {
                    c.steer(item.text.clone(), item.attachments.clone(), how == BusySend::Interrupt, item.id);
                }
                self.steering.write().entry(id.to_string()).or_default().push(item);
            }
            BusySend::Steer => {
                self.queue.write().entry(id.to_string()).or_default().push(item);
                self.toast(format!("{} can't take messages while it works, so this is queued for when it finishes", agent.display_name()));
            }
            BusySend::Queue => self.queue.write().entry(id.to_string()).or_default().push(item),
            BusySend::Interrupt => {
                self.queue.write().entry(id.to_string()).or_default().insert(0, item);
                self.stopping.write().insert(id.to_string(), true);
                if let Some(c) = self.running.read().get(id) {
                    c.cancel();
                }
            }
        }
    }

    /// Take back a message sent into the running turn that the agent hasn't
    /// read yet; it goes back into the composer (see `Unsteered`).
    pub fn unsteer(mut self, id: &str, key: u64) {
        if let Some(c) = self.running.read().get(id) {
            self.ui.write().unsteering.insert(key);
            c.unsteer(key);
        }
    }

    pub fn queue_move(mut self, id: &str, from: usize, to: usize) {
        if let Some(v) = self.queue.write().get_mut(id) {
            if from < v.len() && from != to {
                let item = v.remove(from);
                v.insert(to.min(v.len()), item);
            }
        }
    }

    pub fn queue_remove(mut self, id: &str, qid: u64) {
        let mut q = self.queue.write();
        if let Some(v) = q.get_mut(id) {
            v.retain(|x| x.id != qid);
            if v.is_empty() {
                q.remove(id);
            }
        }
    }

    pub fn queue_update(mut self, id: &str, qid: u64, text: String, attachments: Vec<Part>) {
        if let Some(item) = self.queue.write().get_mut(id).and_then(|v| v.iter_mut().find(|x| x.id == qid)) {
            item.text = text;
            item.attachments = attachments;
        }
    }

    /// Take a queued message out and send it with `how` (or now, when the
    /// agent has finished meanwhile).
    pub fn queue_send(self, id: &str, qid: u64, how: BusySend) {
        let item = self.queue.peek().get(id).and_then(|v| v.iter().find(|x| x.id == qid).cloned());
        let Some(item) = item else { return };
        self.queue_remove(id, qid);
        if self.replying(id) {
            self.send_while_busy(id, item.text, item.attachments, how);
        } else {
            self.send(Some(id.to_string()), item.text, item.attachments);
        }
    }

    /// Answer request `request_id` of a running agent.
    pub fn respond_permission(mut self, session_id: &str, request_id: &str, reply: Reply) {
        let left = {
            let mut p = self.permissions.write();
            let v = p.entry(session_id.to_string()).or_default();
            v.retain(|r| r.id != request_id);
            v.len()
        };
        if let Some(ctrl) = self.running.read().get(session_id) {
            ctrl.respond(request_id, reply);
        }
        if left == 0 {
            self.mutate_session(session_id, |s| s.status = SessionStatus::Running);
        }
    }

    fn create_session_from_draft(mut self) -> anyhow::Result<String> {
        let d = self.draft.read().clone();
        let ws = d.workspace.clone().map(|p| {
            let mut w = WorkspaceRef::from_path(p.clone());
            let path = PathBuf::from(&p);
            if git::is_repo(&path) {
                w.branch = git::current_branch(&path);
                w.remote = git::remote_url(&path);
            }
            w
        });
        let mut s = Session::new(d.agent.clone(), ws.clone());
        s.model = d.model.clone();
        s.effort = d.effort.clone();
        s.fast = d.fast && lary_agents::request::takes_fast(&d.agent);
        s.ultracode = d.ultracode && d.agent == AgentKind::ClaudeCode;
        s.mode = d.mode.clone();
        s.permission = d.permission.clone();
        s.account_id = d.account_id.clone();
        s.run_as = d.run_as.clone().filter(|_| d.agent == AgentKind::ClaudeCode);
        if d.worktree {
            if let Some(w) = &ws {
                let repo = PathBuf::from(&w.path);
                // A worktree that's already there: the chat runs in it.
                let existing = d.existing_worktree.as_ref().and_then(|p| git::worktrees(&repo).into_iter().find(|t| &t.path == p));
                if let Some(t) = existing {
                    let branch = t.name();
                    s.environment = Environment::Worktree { path: t.path, branch, base: w.branch.clone() };
                } else if git::is_repo(&repo) {
                    let short = &s.id[s.id.len() - 6..];
                    let branch = format!("lary/agent-{short}");
                    let base_dir = self
                        .config
                        .read()
                        .settings
                        .worktrees_dir
                        .clone()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| store().worktrees_dir());
                    let dir = base_dir.join(&w.name).join(format!("agent-{short}"));
                    git::create_worktree(&repo, &dir, &branch, d.base_branch.as_deref())?;
                    s.environment = Environment::Worktree {
                        path: dir.to_string_lossy().to_string(),
                        branch,
                        base: d.base_branch.clone().or_else(|| w.branch.clone()),
                    };
                }
            }
        }
        if let Some(p) = &d.workspace {
            let exists = self.config.read().workspace_by_path(p).is_some();
            if !exists {
                self.update_config(|c| {
                    c.add_workspace(p);
                });
            }
        }
        let id = s.id.clone();
        // What was picked in the box for this prompt (@ an agent to run as,
        // a / mode) went with it: the next new chat starts clear.
        {
            let mut d = self.draft.write();
            d.run_as = None;
            d.mode = None;
        }
        self.save_session(&s);
        self.put_session(s);
        self.ensure_tab(&View::Agent(id.clone()), true);
        // Its project opens, so the new chat is seen arriving in it.
        self.set_group_open(&project_key(d.workspace.as_deref()), true);
        Ok(id)
    }

    // ------------------------------------------------------------- session ops

    pub fn rename(self, id: &str, title: String) {
        let t = title.trim().to_string();
        if !t.is_empty() {
            self.update_session(id, |s| s.title = t);
        }
    }

    pub fn toggle_pin(self, id: &str) {
        let pinned = !self.sessions.peek().iter().find(|s| s.id == id).is_some_and(|s| s.pinned);
        self.set_flags(id, move |s| s.pinned = pinned, move |s| s.pinned = pinned);
    }

    pub fn set_unread(self, id: &str, unread: bool) {
        self.set_flags(id, move |s| s.unread = unread, move |s| s.unread = unread);
    }

    /// Change a chat's own flags (pinned, unread, archived). A chat that
    /// isn't open is changed on disk in the background, its sidebar row at
    /// once: loading a very large chat on the UI thread would freeze the
    /// window.
    fn set_flags(mut self, id: &str, f: impl FnOnce(&mut Session) + Send + 'static, row: impl FnOnce(&mut SessionSummary)) {
        if self.is_loaded(id) {
            return self.update_session(id, f);
        }
        if let Some(s) = self.sessions.write().iter_mut().find(|s| s.id == id) {
            row(s);
        }
        let id = id.to_string();
        spawn_forever(async move {
            let _ = tokio::task::spawn_blocking(move || {
                let mut s = store().load(&id)?;
                f(&mut s);
                store().save(&s)
            })
            .await;
        });
    }

    /// Start new chats in project `path` (Home when `None`), with the
    /// project's own defaults: its first agent, where its chats run.
    pub fn pick_project(mut self, path: Option<String>) {
        let project = match path.as_deref() {
            Some(p) => self.config.peek().project_for(p).cloned(),
            None => Some(self.config.peek().home_project()),
        };
        let mut d = self.draft.write();
        d.set_workspace(path);
        if let Some(w) = project {
            if let Some(first) = w.agents.first().filter(|_| !w.agents.contains(&d.agent)) {
                d.agent = first.clone();
                d.model = None;
                d.mode = None;
                d.permission = None;
                d.account_id = None;
            }
            if let Some(wt) = w.worktree {
                d.worktree = wt;
            }
        }
    }

    /// Pin or unpin the project at `path` (a folder chats ran in becomes a
    /// project of its own to be pinned).
    pub fn toggle_project_pin(self, path: &str) {
        let path = path.to_string();
        self.update_config(move |c| {
            let id = c.workspace_by_path(&path).map(|w| w.id.clone()).unwrap_or_else(|| c.add_workspace(&path).id);
            if let Some(w) = c.workspaces.iter_mut().find(|w| w.id == id) {
                w.pinned = !w.pinned;
            }
        });
    }

    /// Pin or unpin Home.
    pub fn toggle_home_pin(self) {
        self.update_config(|c| {
            let mut h = c.home_project();
            h.pinned = !h.pinned;
            c.home_project = Some(h);
        });
    }

    /// Edit Home: its name, look, agents and where its chats run.
    pub fn edit_home(mut self) {
        self.ui.write().modal = Some(Modal::Project(Some(lary_core::config::HOME_PROJECT.into()), None));
    }

    /// Edit the project at `path` (a folder that isn't one yet opens as a
    /// new project for it), or create one (`None`).
    pub fn edit_project(mut self, path: Option<&str>) {
        let id = path.and_then(|p| self.config.peek().workspace_by_path(p).map(|w| w.id.clone()));
        let modal = match id {
            Some(id) => Modal::Project(Some(id), None),
            None => Modal::Project(None, path.map(String::from)),
        };
        self.ui.write().modal = Some(modal);
    }

    /// Look for a newer release. `quiet` (the automatic look) keeps failures
    /// (offline, no releases yet) out of sight.
    pub fn check_updates(self, quiet: bool) {
        spawn_forever(async move {
            self.look_for_update(quiet).await;
        });
    }

    /// Look for a newer release and say what was found. The automatic look
    /// (`quiet`) keeps failures out of sight and downloads what it finds
    /// unless the user only wants to be told. Returns whether GitHub could
    /// be asked (the automatic look tries again soon when it couldn't).
    pub async fn look_for_update(mut self, quiet: bool) -> bool {
        let before = self.update.peek().clone();
        if matches!(before, UpdateState::Checking | UpdateState::Downloading { .. }) {
            return true;
        }
        let waiting = matches!(before, UpdateState::Ready { .. });
        if !quiet && !waiting {
            self.update.set(UpdateState::Checking);
        }
        let channel = self.config.peek().settings.update_channel;
        let found = match crate::update::check(channel).await {
            Ok(found) => found,
            Err(_) if quiet => return false,
            Err(e) => {
                self.update.set(UpdateState::Failed(format!("{e:#}")));
                return false;
            }
        };
        // A release already downloaded waits for a restart: only a newer
        // one takes its place.
        if let UpdateState::Ready { version, .. } = &before {
            if !found.as_ref().is_some_and(|r| crate::version::newer(&r.version, version)) {
                return true;
            }
        }
        let fresh = found.is_some();
        self.update.set(match found {
            Some(rel) => UpdateState::Available(rel),
            None => UpdateState::UpToDate,
        });
        // Found on its own: download it now unless the user only wants to
        // be told.
        let mode = self.config.peek().settings.updates;
        if fresh && quiet && matches!(mode, lary_core::UpdateMode::Download | lary_core::UpdateMode::Install) {
            self.download_update();
        }
        true
    }

    /// Put a downloaded release in place when Lary closes (the Install
    /// mode): it waits for this process to end, replaces it, and stays
    /// closed. Called by every way of closing (once).
    pub fn install_on_exit(self) {
        static HANDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if self.config.peek().settings.updates != lary_core::UpdateMode::Install {
            return;
        }
        if let UpdateState::Ready { path, .. } = self.update.peek().clone() {
            if HANDED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            if let Err(e) = crate::update::install_after_exit(&path) {
                tracing::warn!("installing the update on exit: {e:#}");
            }
        }
    }

    /// Download the available release (checked against its checksum).
    pub fn download_update(mut self) {
        let UpdateState::Available(rel) = self.update.peek().clone() else { return };
        self.update.set(UpdateState::Downloading { version: rel.version.clone(), got: 0, total: rel.size });
        spawn_forever(async move {
            let version = rel.version.clone();
            let mut shown = 0u64;
            let r = crate::update::download(&rel, |got, total| {
                // A redraw per percent, not per chunk.
                let pct = if total > 0 { got * 100 / total } else { 0 };
                if pct != shown {
                    shown = pct;
                    self.update.set(UpdateState::Downloading { version: version.clone(), got, total });
                }
            })
            .await;
            self.update.set(match r {
                Ok(path) => UpdateState::Ready { version, path },
                Err(e) => UpdateState::Failed(format!("{e:#}")),
            });
        });
    }

    /// Close and let the downloaded release take this one's place.
    pub fn restart_to_update(self) {
        let UpdateState::Ready { path, .. } = self.update.peek().clone() else { return };
        if !self.running.peek().is_empty() {
            return self.toast("Agents are still working — stop them or wait, then restart to update");
        }
        match crate::update::restart_into(&path) {
            Ok(()) => std::process::exit(0),
            Err(e) => self.toast_err(format!("Could not start the update: {e:#}")),
        }
    }

    /// Clear every unread dot (sessions not open are saved off the UI thread).
    pub fn mark_all_read(mut self) {
        let ids: Vec<String> = self.sessions.peek().iter().filter(|s| s.unread).map(|s| s.id.clone()).collect();
        if ids.is_empty() {
            return self.toast("Nothing unread");
        }
        for s in self.sessions.write().iter_mut() {
            s.unread = false;
        }
        let (open, closed): (Vec<String>, Vec<String>) = ids.iter().cloned().partition(|id| self.is_loaded(id));
        for id in &open {
            self.update_session(id, |s| s.unread = false);
        }
        spawn_forever(async move {
            let _ = tokio::task::spawn_blocking(move || {
                for id in closed {
                    if let Ok(mut s) = store().load(&id) {
                        s.unread = false;
                        let _ = store().save(&s);
                    }
                }
            })
            .await;
        });
        let n = ids.len();
        self.toast(format!("Marked {n} session{} as read", if n == 1 { "" } else { "s" }));
    }

    pub fn toggle_archive(self, id: &str) {
        let archived = !self.sessions.peek().iter().find(|s| s.id == id).is_some_and(|s| s.archived);
        let at = archived.then(chrono::Utc::now);
        self.set_flags(
            id,
            move |s| {
                s.archived = archived;
                s.archived_at = at;
            },
            move |s| {
                s.archived = archived;
                s.archived_at = at;
            },
        );
        if archived {
            let cur = self.current_id().as_deref() == Some(id);
            self.forget_tabs(id);
            if cur {
                self.set_view(View::Home);
            }
        }
    }

    /// Delete a chat: it moves to the deleted ones (Settings → Sessions →
    /// Deleted), kept for the days set there, its worktree with it, until
    /// it's restored or goes for good.
    pub fn delete(self, id: &str) {
        self.stop(id);
        if let Some(s) = self.peek_session(id, |s| s.clone()) {
            // What it holds now, before it goes.
            let _ = store().save(&s);
        }
        let title = self.sessions.peek().iter().find(|s| s.id == id).map(|s| s.title.clone()).unwrap_or_default();
        if let Err(e) = store().trash(id) {
            return self.toast_err(format!("Delete failed: {e}"));
        }
        let cur = self.view.peek().session_id() == Some(id);
        self.forget_session(id);
        if cur {
            self.navigate(View::Home);
        }
        self.toast(match self.config.peek().settings.trash_days {
            Some(d) => format!("Deleted “{title}” · kept {d} days in Settings → Sessions"),
            None => format!("Deleted “{title}” · kept in Settings → Sessions"),
        });
        bump_trash();
    }

    /// A deleted chat back in the sidebar.
    pub fn restore_chat(self, id: &str) {
        match store().restore(id) {
            Ok(()) => {
                self.refresh_sessions();
                self.toast("Restored");
            }
            Err(e) => self.toast_err(format!("Couldn't restore it: {e:#}")),
        }
        bump_trash();
    }

    /// Delete a deleted chat for good, and the worktree Lary made for it.
    pub fn purge_chat(self, id: &str) {
        purge(id);
        bump_trash();
        sweep_media_later();
    }

    /// Deleted chats past their days go for good; archived chats past
    /// theirs (when that's on) move to the deleted ones. At start and every
    /// few hours.
    pub fn sweep(self) {
        let (trash_days, archive_days) = {
            let s = &self.config.peek().settings;
            (s.trash_days, s.archive_days)
        };
        let now = chrono::Utc::now();
        if let Some(d) = archive_days {
            let old: Vec<String> = store()
                .list()
                .into_iter()
                .filter(|s| s.archived && !self.is_running(&s.id))
                .filter(|s| now - s.archived_at.unwrap_or(s.updated_at) > chrono::Duration::days(d as i64))
                .map(|s| s.id)
                .collect();
            for id in old {
                self.stop(&id);
                let _ = store().trash(&id);
                self.forget_session(&id);
            }
        }
        if let Some(d) = trash_days {
            let gone: Vec<_> = store().trashed().into_iter().filter(|t| now - t.deleted_at > chrono::Duration::days(d as i64)).collect();
            for t in &gone {
                purge(&t.summary.id);
            }
            if !gone.is_empty() {
                sweep_media_later();
            }
        }
        bump_trash();
    }

    pub fn fork(self, id: &str, message_id: Option<String>) {
        if !self.ensure_loaded(id) {
            return;
        }
        let forked = self.peek_session(id, |s| s.fork(message_id.as_deref()));
        if let Some(f) = forked {
            let fid = f.id.clone();
            self.save_session(&f);
            self.put_session(f);
            self.open_session(&fid);
            self.toast("Forked into a new agent");
        }
    }

    /// Hand the session to another agent. Agents that can load native
    /// sessions get a real resumable session file; others receive the
    /// transcript as context on the next turn.
    pub fn port(self, id: &str, target: AgentKind) {
        if !self.ensure_loaded(id) {
            return;
        }
        let cfg = self.config.read().clone();
        let mut note = String::new();
        let target2 = target.clone();
        let running = RUNNING_AS.peek().contains_key(id);
        self.update_session(id, |s| {
            if s.agent == target2 {
                return;
            }
            let from = s.agent.display_name();
            if lary_formats::supports_native_export(&target2) {
                let home = account_home(&cfg, &target2, s.account_id.as_deref());
                match lary_formats::export_native(s, &target2, home.as_deref()) {
                    Ok(link) => {
                        store().set_import_record(&import_key(&target2, &link.id), ImportRecord::linked(&s.id));
                        store().flush_imports();
                        s.set_native_link(link);
                        note = format!("Ported from {from} to {} (native session)", target2.display_name());
                    }
                    Err(e) => {
                        tracing::warn!("native export failed: {e}");
                        note = format!("Ported from {from} to {} (context handoff)", target2.display_name());
                    }
                }
            } else {
                note = format!("Ported from {from} to {} (context handoff)", target2.display_name());
            }
            s.agent = target2.clone();
            s.model = None;
            s.effort = None;
            s.mode = None;
            s.permission = None;
            s.account_id = None;
            // (An agent of the old harness still at work stays that one.)
            if running {
                note = format!("{note}. What's running now goes on in {from} until its next message");
            }
            s.push(Message::new(Role::System, vec![Part::Notice { text: note.clone() }]));
        });
        if !note.is_empty() {
            self.toast(note);
        }
    }

    // The model card's choices are the chat's from its next turn. An agent
    // already running keeps what it started with (see `Setup`): the chat
    // says so once, and what's sent meanwhile waits for a new turn.

    pub fn set_session_model(self, id: &str, model: Option<String>) {
        let was = self.moved(id);
        self.update_session(id, |s| s.model = model);
        self.changed_while_running(id, was);
    }

    pub fn set_session_effort(self, id: &str, effort: Option<String>) {
        let was = self.moved(id);
        self.update_session(id, |s| s.effort = effort);
        self.changed_while_running(id, was);
    }

    /// Claude Code's fast mode for this chat (from its next turn).
    pub fn set_session_fast(self, id: &str, fast: bool) {
        let was = self.moved(id);
        self.update_session(id, |s| s.fast = fast);
        self.changed_while_running(id, was);
    }

    pub fn set_session_ultracode(self, id: &str, on: bool) {
        let was = self.moved(id);
        self.update_session(id, |s| {
            s.ultracode = on;
            // From before it was an option: the effort it stood in for.
            if s.effort.as_deref() == Some("ultracode") {
                s.effort = None;
            }
        });
        self.changed_while_running(id, was);
    }

    /// A chat's name, icon and colour, and whether it's pinned or archived
    /// (its Edit dialog).
    pub fn edit_chat(self, id: &str, title: String, icon: Option<String>, color: Option<String>, pinned: bool, archived: bool) {
        let at = archived.then(chrono::Utc::now);
        let was_archived = self.sessions.peek().iter().find(|s| s.id == id).is_some_and(|s| s.archived);
        let title = title.trim().to_string();
        let (t1, i1, c1) = (title.clone(), icon.clone(), color.clone());
        self.set_flags(
            id,
            move |s| {
                if !title.is_empty() {
                    s.title = title;
                }
                s.icon = icon;
                s.color = color;
                s.pinned = pinned;
                if s.archived != archived {
                    s.archived = archived;
                    s.archived_at = at;
                }
            },
            move |s| {
                if !t1.is_empty() {
                    s.title = t1;
                }
                s.icon = i1;
                s.color = c1;
                s.pinned = pinned;
                if s.archived != archived {
                    s.archived = archived;
                    s.archived_at = at;
                }
            },
        );
        if archived && !was_archived && self.current_id().as_deref() == Some(id) {
            self.forget_tabs(id);
            self.set_view(View::Home);
        }
    }

    pub fn set_session_mode(self, id: &str, mode: Option<String>) {
        self.update_session(id, |s| s.mode = mode);
    }

    /// Option of the agent's second mode group (permissions / autonomy).
    pub fn set_session_permission(self, id: &str, permission: Option<String>) {
        self.update_session(id, |s| s.permission = permission);
    }

    /// Run a chat as another of its agent's accounts. Its conversation so far
    /// goes along: a copy of it in that account's own folder (where its agent
    /// looks), else the context handed over on the next message.
    pub fn switch_account(self, id: &str, account: String) {
        if !self.ensure_loaded(id) {
            return;
        }
        let cfg = self.config.read().clone();
        let label = cfg.account(&account).map(|a| a.label.clone()).unwrap_or_default();
        // An agent running right now stays the account it started as (a
        // process can't change its sign-in): the name of that one.
        let still = RUNNING_AS.peek().get(id).and_then(|s| s.account.clone()).filter(|a| *a != account).and_then(|a| cfg.account(&a).map(|x| x.label.clone()));
        let mut note = String::new();
        self.update_session(id, |s| {
            let current = s.account_id.clone().or_else(|| cfg.default_account(&s.agent).map(|a| a.id.clone()));
            if current.as_deref() == Some(account.as_str()) {
                return;
            }
            s.account_id = Some(account.clone());
            let agent = s.agent.clone();
            if s.native_link(&agent).is_none() || s.messages.is_empty() {
                return;
            }
            // Claude Code's own transcript goes along as it is: its next turn
            // brings it into that account's folder.
            if agent == AgentKind::ClaudeCode {
                note = match &still {
                    Some(old) => format!("Runs as “{label}” from its next message. What's running now goes on as “{old}” until then"),
                    None => format!("Now runs as “{label}”"),
                };
                s.push(Message::new(Role::System, vec![Part::Notice { text: note.clone() }]));
                return;
            }
            let home = account_home(&cfg, &agent, Some(&account));
            match lary_formats::supports_native_export(&agent).then(|| lary_formats::export_native(s, &agent, home.as_deref())) {
                Some(Ok(link)) => {
                    store().set_import_record(&import_key(&agent, &link.id), ImportRecord::linked(&s.id));
                    store().flush_imports();
                    s.set_native_link(link);
                    note = format!("Now runs as “{label}”");
                }
                _ => {
                    s.native.retain(|l| l.agent != agent);
                    note = format!("Now runs as “{label}” (the conversation so far goes along with the next message)");
                }
            }
            if let Some(old) = &still {
                note = format!("{note}. What's running now goes on as “{old}” until its next message");
            }
            s.push(Message::new(Role::System, vec![Part::Notice { text: note.clone() }]));
        });
        if !note.is_empty() {
            self.toast(note);
        }
    }

    pub fn export(self, id: &str, format: ExportFormat) {
        if !self.ensure_loaded(id) {
            return;
        }
        let Some(mut s) = self.peek_session(id, |s| s.clone()) else { return };
        // Whole, in one file: its subagents' transcripts are files of their
        // own in Lary's folder.
        store().inline_subs(&mut s.messages);
        let text = match lary_formats::export_string(&s, format) {
            Ok(t) => t,
            Err(e) => return self.toast_err(e.to_string()),
        };
        let name = format!("{}.{}", sanitize_filename(&s.title), format.extension());
        spawn_forever(async move {
            let file = rfd::AsyncFileDialog::new().set_file_name(&name).save_file().await;
            if let Some(f) = file {
                match std::fs::write(f.path(), text) {
                    Ok(()) => self.toast(format!("Exported to {}", f.path().display())),
                    Err(e) => self.toast_err(format!("Export failed: {e}")),
                }
            }
        });
    }

    /// Open the session in the agent's own CLI in a terminal window.
    /// Sign `account` in: its agent's login in a terminal, in its own folder.
    /// The browser decides which account it signs in to.
    pub fn sign_in(self, account: &lary_core::Account) {
        let Some(login) = account.agent.spec().login_command else {
            return self.toast(format!("{} signs in from its own app", account.agent.display_name()));
        };
        let (app, account) = (self, account.clone());
        spawn_forever(async move {
            let agent = account.agent.clone();
            // Lary's own copy signs in (fetched first when it's needed).
            if lary_agents::request::uses_lary_copy(&app.config.peek(), &agent) && lary_agents::runtime::program(&agent).is_none() && crate::agent_versions::fetch_lary_copy(app, agent.clone()).await.is_err() {
                return;
            }
            let program = lary_agents::request::program_for(&app.config.peek(), &agent);
            // Codex signs in the way its own clients do: through its app
            // server, on OpenAI's page in the browser.
            if let (AgentKind::Codex, AccountAuth::ConfigDir { path }, Some(p)) = (&agent, &account.auth, program.as_ref()) {
                app.toast(format!("Sign in to “{}” on OpenAI's page in your browser…", account.label));
                match lary_agents::codex_login::chatgpt(p, std::path::Path::new(path), |url| {
                    let _ = open::that(url);
                })
                .await
                {
                    Ok(()) => {
                        app.toast(format!("“{}” is signed in", account.label));
                        // Its row reads the sign-in again.
                        recheck_accounts();
                    }
                    Err(e) => app.toast_err(format!("Codex sign-in: {e:#}")),
                }
                return;
            }
            // The agent's own sign-in, by its full path, in the account's folder.
            let cmd = match program {
                Some(p) => program_line(&p, login.split_once(' ').map(|(_, r)| r).unwrap_or("")),
                None => login.to_string(),
            };
            let cmd = as_account(&agent, Some(&account), &cmd);
            let cwd = dirs::home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| ".".into());
            match open_terminal(&cwd, &cmd) {
                Ok(()) => app.toast(format!("Sign in to “{}” in the terminal. In the browser, use the account you want for it, switching there if it shows another.", account.label)),
                Err(e) => app.toast_err(format!("Could not open a terminal: {e}")),
            }
        });
    }

    /// Run `claude setup-token` in a terminal with the Claude Code Lary
    /// runs (its own copy, fetched first when it's needed), for the token
    /// a Setup token account takes.
    pub fn setup_token(self) {
        let app = self;
        spawn_forever(async move {
            let agent = AgentKind::ClaudeCode;
            if lary_agents::request::uses_lary_copy(&app.config.peek(), &agent) && lary_agents::runtime::program(&agent).is_none() && crate::agent_versions::fetch_lary_copy(app, agent.clone()).await.is_err() {
                return;
            }
            let cmd = match lary_agents::request::program_for(&app.config.peek(), &agent) {
                Some(p) => program_line(&p, "setup-token"),
                None => "claude setup-token".to_string(),
            };
            let cwd = dirs::home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| ".".into());
            match open_terminal(&cwd, &cmd) {
                Ok(()) => app.toast("Sign in in the terminal, then paste the token it prints"),
                Err(e) => app.toast_err(format!("Could not open a terminal: {e}")),
            }
        });
    }

    pub fn open_in_terminal(self, id: &str) {
        let Some(s) = self.peek_session(id, |s| s.clone()) else { return };
        let cwd = s.cwd().unwrap_or_else(|| ".".into());
        let link = s.native_link(&s.agent).cloned();
        let cmd = match (&s.agent, link) {
            (AgentKind::ClaudeCode, Some(l)) => format!("claude --resume {}", l.id),
            (AgentKind::Codex, Some(l)) => format!("codex resume {}", l.id),
            (AgentKind::Cursor, Some(l)) => format!("cursor-agent --resume {}", l.id),
            (AgentKind::Gemini, Some(_)) => "gemini --resume latest".to_string(),
            (AgentKind::OpenCode, Some(l)) => format!("opencode --session {}", l.id),
            (AgentKind::Pi, Some(l)) => format!("pi --session {}", l.path.unwrap_or(l.id)),
            (a, _) => a.spec().binaries.first().map(|b| b.to_string()).unwrap_or_default(),
        };
        if cmd.is_empty() {
            return self.toast("This agent has no CLI to open.");
        }
        // As the chat's account: a session in an account's own folder is
        // found only there.
        let cmd = {
            let cfg = self.config.peek();
            let acc = s.account_id.as_deref().and_then(|a| cfg.account(a)).or_else(|| cfg.default_account(&s.agent)).cloned();
            as_account(&s.agent, acc.as_ref(), &cmd)
        };
        match open_terminal(&cwd, &cmd) {
            Ok(()) => self.toast(format!("Opened: {cmd}")),
            Err(e) => self.toast_err(format!("Could not open a terminal: {e}")),
        }
    }

    // ------------------------------------------------------------- import / detect

    pub fn detect_agents(mut self) {
        let cfg = self.config.read().clone();
        spawn_forever(async move {
            let found = lary_agents::detect_all(&cfg).await;
            self.detected.set(found);
        });
    }

    /// Import every harness's sessions (Companion mode only).
    pub fn sync_imports(mut self, quiet: bool) {
        if !self.companion() {
            return;
        }
        let agents: Vec<AgentKind> = {
            let cfg = self.config.read();
            lary_formats::importable_agents().into_iter().filter(|a| cfg.agent(a).import && cfg.agent(a).enabled).collect()
        };
        self.sync_status.set("Importing sessions…".into());
        spawn_forever(async move {
            // Chats running here are left alone; the changed ones are loaded
            // off the UI thread and swapped into any open view.
            let report = tokio::task::spawn_blocking(move || {
                let r = lary_formats::sync_skipping(store(), &agents, &crate::live::is_busy);
                let fresh: Vec<Session> = r.changed.iter().filter_map(|id| store().load(id).ok()).collect();
                (r, fresh)
            })
            .await;
            match report {
                Ok((r, fresh)) => {
                    for s in fresh {
                        if !self.is_running(&s.id) {
                            self.apply_external(s);
                        }
                    }
                    let msg = if r.imported + r.updated == 0 {
                        "Sessions up to date".to_string()
                    } else {
                        format!("Imported {} · updated {}", r.imported, r.updated)
                    };
                    self.sync_status.set(msg.clone());
                    if !quiet || r.imported + r.updated > 0 {
                        self.toast(msg);
                    }
                    for e in r.errors.iter().take(3) {
                        tracing::warn!("import: {e}");
                    }
                }
                Err(e) => self.sync_status.set(format!("Import failed: {e}")),
            }
            self.refresh_sessions();
        });
    }

    pub fn import_files(self) {
        spawn_forever(async move {
            let files = rfd::AsyncFileDialog::new()
                .add_filter("Sessions & chat exports", &["jsonl", "json", "md", "zip"])
                .pick_files()
                .await;
            let Some(files) = files else { return };
            let mut count = 0;
            for f in files {
                match lary_formats::import_file(f.path()) {
                    Ok(mut list) => {
                        // Imported by hand: Lary's own.
                        for s in &mut list {
                            s.origin.managed = true;
                        }
                        count += list.len();
                        let _ = store().save_many(&list);
                    }
                    Err(e) => self.toast_err(format!("{}: {e}", f.file_name())),
                }
            }
            if count > 0 {
                self.toast(format!("Imported {count} session{}", if count == 1 { "" } else { "s" }));
            }
            self.refresh_sessions();
        });
    }

    pub fn pick_workspace(mut self, for_draft: bool) {
        spawn_forever(async move {
            if let Some(dir) = rfd::AsyncFileDialog::new().pick_folder().await {
                let p = dir.path().to_string_lossy().to_string();
                self.update_config(|c| {
                    c.add_workspace(&p);
                });
                if for_draft {
                    self.draft.write().set_workspace(Some(p));
                }
            }
        });
    }

    pub fn attach_files(self, mut target: Signal<Vec<Part>>) {
        spawn_forever(async move {
            if let Some(files) = rfd::AsyncFileDialog::new().pick_files().await {
                for f in files {
                    let path = f.path().to_string_lossy().to_string();
                    let lower = path.to_lowercase();
                    let is_img = [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| lower.ends_with(e));
                    let part = if is_img {
                        Part::Image { mime: None, source: MediaSource::Path { path } }
                    } else {
                        Part::File { path, mime: None, text: None }
                    };
                    target.write().push(part);
                }
            }
        });
    }
}

impl App {
    /// Edit a past prompt in place: the prompt and everything after it are
    /// replaced by the new one, and the agent's own session follows as far
    /// as the agent allows ([`lary_formats::Rewind`]). Where it can't, the
    /// reply says so.
    pub fn edit_and_resend(self, session_id: &str, message_id: &str, text: String, attachments: Vec<Part>) {
        if (text.trim().is_empty() && attachments.is_empty()) || !self.ensure_loaded(session_id) {
            return;
        }
        if self.is_running(session_id) {
            return self.toast("Stop the agent before editing an earlier prompt");
        }
        let cfg = self.config.read().clone();
        let found = self.peek_session(session_id, |s| {
            let idx = s.messages.iter().position(|m| m.id == message_id)?;
            let home = account_home(&cfg, &s.agent, s.account_id.as_deref());
            let old_link = s.native_link(&s.agent).map(|l| l.id.clone());
            Some((idx, lary_formats::rewind(s, idx, home.as_deref()), s.agent.clone(), old_link))
        });
        let Some(Some((idx, rewind, agent, old_link))) = found else { return };
        let name = agent.display_name();
        let notice = match &rewind {
            lary_formats::Rewind::ResumeAt(_) | lary_formats::Rewind::Fresh => None,
            lary_formats::Rewind::Copy(_) => Some(format!("{name} can't rewind its own session: it continues from a copy written up to this prompt.")),
            lary_formats::Rewind::Handoff if old_link.is_some() => {
                Some(format!("{name} can't rewind its own chat: it continues in a new one, with the conversation before this prompt as context."))
            }
            lary_formats::Rewind::Handoff => None,
        };
        // Whatever the agent writes to its old session no longer belongs here.
        if let Some(old) = &old_link {
            store().set_import_record(&import_key(&agent, old), ImportRecord::linked(session_id));
        }
        if let lary_formats::Rewind::Copy(link) = &rewind {
            store().set_import_record(&import_key(&agent, &link.id), ImportRecord::linked(session_id));
        }
        store().flush_imports();
        self.update_session(session_id, move |s| {
            s.messages.truncate(idx);
            match rewind {
                lary_formats::Rewind::ResumeAt(at) => {
                    if let Some(l) = s.native_link_mut(&agent) {
                        l.resume_at = Some(at);
                        l.synced_messages = idx;
                    }
                }
                lary_formats::Rewind::Copy(link) => s.set_native_link(link),
                lary_formats::Rewind::Fresh | lary_formats::Rewind::Handoff => s.native.retain(|l| l.agent != agent),
            }
            s.recompute_usage();
        });
        if self.editing.peek().msg.as_deref() == Some(message_id) {
            self.set_edit(None);
        }
        self.send_with(Some(session_id.to_string()), text, attachments, notice);
    }

    /// Thumbs up / down on an assistant message (kept in the session extras).
    pub fn set_feedback(self, session_id: &str, message_id: &str, value: Option<&str>) {
        let key = format!("feedback:{message_id}");
        let v = value.map(|s| s.to_string());
        self.update_session(session_id, move |s| match v {
            Some(v) => {
                s.extra.insert(key, serde_json::Value::String(v));
            }
            None => {
                s.extra.remove(&key);
            }
        });
    }

    /// Open the session's folder in an editor (Cursor, then VS Code, else the file manager).
    pub fn open_in_ide(self, id: &str) {
        let Some(dir) = self.peek_session(id, |s| s.cwd()).flatten() else {
            return self.toast("This agent has no folder");
        };
        for editor in ["cursor", "code"] {
            if let Some(bin) = lary_agents::detect::which_program(editor) {
                let (prog, prefix) = lary_agents::request::unwrap_shim(&bin);
                let mut c = std::process::Command::new(prog);
                c.args(prefix).arg(&dir);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    c.creation_flags(0x0800_0000);
                }
                if c.spawn().is_ok() {
                    return;
                }
            }
        }
        let _ = open::that(&dir);
    }

    /// Copy text to the system clipboard.
    pub fn copy_text(self, text: &str) {
        // Objects' invisible marks (see ui::mentions) stay in the text box.
        let text: String = text.chars().filter(|c| !matches!(*c, crate::ui::mentions::OPEN | crate::ui::mentions::CLOSE)).collect();
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
            Ok(()) => {}
            Err(e) => self.toast_err(format!("Copy failed: {e}")),
        }
    }

    /// Put an image (as shown: a data URL, a file, or a web address) on the
    /// clipboard as a picture.
    pub fn copy_image(self, src: String) {
        spawn(async move {
            let done = match image_bytes(&src).await {
                Ok((bytes, _)) => tokio::task::spawn_blocking(move || -> Result<(), String> {
                    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgba8();
                    let (w, h) = img.dimensions();
                    let data = arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(img.into_raw()) };
                    arboard::Clipboard::new().and_then(|mut c| c.set_image(data)).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string())),
                Err(e) => Err(e),
            };
            match done {
                Ok(()) => self.toast("Image copied".to_string()),
                Err(e) => self.toast_err(format!("Couldn't copy the image: {e}")),
            }
        });
    }

    /// Save an image where the user picks.
    pub fn save_image(self, src: String) {
        spawn(async move {
            let (bytes, ext) = match image_bytes(&src).await {
                Ok(b) => b,
                Err(e) => return self.toast_err(format!("Couldn't save the image: {e}")),
            };
            let pick = rfd::AsyncFileDialog::new().set_file_name(format!("image.{ext}")).add_filter("Image", &[ext.as_str()]).save_file().await;
            if let Some(f) = pick {
                if let Err(e) = std::fs::write(f.path(), &bytes) {
                    self.toast_err(format!("Couldn't save the image: {e}"));
                }
            }
        });
    }

    /// Open an image in the system's viewer (an inline one goes through a
    /// temporary file first).
    pub fn open_image(self, src: String) {
        // One in Lary's folder: its own file.
        if let Some(p) = crate::media::path_of(&src) {
            let _ = open::that(p);
            return;
        }
        if !src.starts_with("data:") {
            let _ = open::that(&src);
            return;
        }
        spawn(async move {
            match image_bytes(&src).await {
                Ok((bytes, ext)) => {
                    use sha2::Digest;
                    let name = format!("lary-image-{}.{ext}", hex_short(&sha2::Sha256::digest(&bytes)));
                    let path = std::env::temp_dir().join(name);
                    match std::fs::write(&path, &bytes) {
                        Ok(()) => {
                            let _ = open::that(&path);
                        }
                        Err(e) => self.toast_err(format!("Couldn't open the image: {e}")),
                    }
                }
                Err(e) => self.toast_err(format!("Couldn't open the image: {e}")),
            }
        });
    }
}

fn hex_short(d: &[u8]) -> String {
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// An image's bytes and a file extension for it, from how it's shown (a
/// data URL, a local path, or a web address).
async fn image_bytes(src: &str) -> Result<(Vec<u8>, String), String> {
    use base64::Engine;
    let ext_of = |mime: &str| match mime {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        _ => "png",
    };
    if let Some(rest) = src.strip_prefix("data:") {
        let (head, data) = rest.split_once(',').ok_or("not an image")?;
        let mime = head.split(';').next().unwrap_or("image/png");
        let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|e| e.to_string())?;
        return Ok((bytes, ext_of(mime).to_string()));
    }
    // One in Lary's folder (shown through Lary's own address): its file.
    if let Some(p) = crate::media::path_of(src) {
        let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "png".into());
        return Ok((bytes, ext));
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        let r = reqwest::get(src).await.map_err(|e| e.to_string())?;
        let mime = r.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("image/png").to_string();
        let bytes = r.bytes().await.map_err(|e| e.to_string())?.to_vec();
        return Ok((bytes, ext_of(&mime).to_string()));
    }
    let path = src.strip_prefix("file:///").unwrap_or(src);
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "png".into());
    Ok((bytes, ext))
}

enum SaveMsg {
    Save(Box<Session>),
    Flush(mpsc::Sender<()>),
}

fn saver() -> &'static Mutex<mpsc::Sender<SaveMsg>> {
    static TX: OnceLock<Mutex<mpsc::Sender<SaveMsg>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SaveMsg>();
        std::thread::Builder::new()
            .name("lary-save".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    // Coalesce: only the newest snapshot of each session is written.
                    let mut pending: Vec<Session> = Vec::new();
                    let mut acks = Vec::new();
                    let mut take = |m: SaveMsg, pending: &mut Vec<Session>| match m {
                        SaveMsg::Save(s) => {
                            pending.retain(|p| p.id != s.id);
                            pending.push(*s);
                        }
                        SaveMsg::Flush(a) => acks.push(a),
                    };
                    take(first, &mut pending);
                    while let Ok(m) = rx.try_recv() {
                        take(m, &mut pending);
                    }
                    for s in pending {
                        let _m = crate::perf::mark("save: write the file");
                        let t0 = Instant::now();
                        match store().save_moving(&s) {
                            // Finished subagents' transcripts went to files
                            // of their own: the chat in memory lets go of
                            // them too.
                            Ok(moved) if !moved.is_empty() => {
                                if let Ok(mut q) = moved_out().lock() {
                                    q.push((s.id.clone(), moved));
                                }
                                moved_signal().notify_one();
                            }
                            Ok(_) => {}
                            Err(e) => tracing::error!("saving {}: {e}", s.id),
                        }
                        let bytes = std::fs::metadata(store().session_path(&s.id)).map(|m| m.len()).unwrap_or(0);
                        if let Ok(mut c) = save_costs().lock() {
                            c.insert(s.id.clone(), (t0.elapsed(), bytes));
                        }
                    }
                    for a in acks {
                        let _ = a.send(());
                    }
                }
            })
            .expect("save thread");
        Mutex::new(tx)
    })
}

/// A chat's id, and what a save of it moved to files.
type MovedOf = (String, Vec<lary_core::store::Moved>);

/// Subagents' transcripts a save wrote to files of their own, by chat: for
/// the chat in memory to let go of (see `App::let_go_of_moved`).
fn moved_out() -> &'static Mutex<Vec<MovedOf>> {
    static MOVED: OnceLock<Mutex<Vec<MovedOf>>> = OnceLock::new();
    MOVED.get_or_init(|| Mutex::new(Vec::new()))
}

fn moved_signal() -> &'static tokio::sync::Notify {
    static SIGNAL: OnceLock<tokio::sync::Notify> = OnceLock::new();
    SIGNAL.get_or_init(tokio::sync::Notify::new)
}

/// What each chat's last save cost: how long it took and how much it wrote
/// (its whole file).
fn save_costs() -> &'static Mutex<HashMap<String, (Duration, u64)>> {
    static COSTS: OnceLock<Mutex<HashMap<String, (Duration, u64)>>> = OnceLock::new();
    COSTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How often a running chat is saved: every 3 seconds while its file is
/// small. A save writes the whole file, so a big chat is saved less often:
/// a second apart for each MB of it (a 40 MB chat every 40 seconds: a
/// megabyte a second to the disk, not thirteen), and never taking more
/// than a thirtieth of the time; 2 minutes apart at most. It's always saved
/// when its turn ends or rests.
fn save_every(id: &str) -> Duration {
    let (cost, bytes) = save_costs().lock().ok().and_then(|c| c.get(id).copied()).unwrap_or_default();
    save_gap(cost, bytes)
}

fn save_gap(cost: Duration, bytes: u64) -> Duration {
    let by_size = Duration::from_secs_f64(bytes as f64 / (1024.0 * 1024.0));
    (cost * 30).max(by_size).clamp(Duration::from_secs(3), Duration::from_secs(120))
}

/// Write a session to disk off the UI thread.
pub fn save_async(s: Session) {
    if let Ok(tx) = saver().lock() {
        let _ = tx.send(SaveMsg::Save(Box::new(s)));
    }
}

/// Wait (briefly) until every queued save is on disk — used when closing.
pub fn flush_saves() {
    crate::ui::terminal::keep_all();
    crate::keep::flush();
    let (ack_tx, ack_rx) = mpsc::channel();
    if let Ok(tx) = saver().lock() {
        if tx.send(SaveMsg::Flush(ack_tx)).is_err() {
            return;
        }
    }
    let _ = ack_rx.recv_timeout(Duration::from_secs(5));
}

/// An imported session still mid-turn in its agent's own app. Claude Code
/// and Codex mark turn ends in the transcript (`external_turn`); a turn left
/// open by a crashed CLI stops counting after a while. Agents without turn
/// markers count while their files are being written (`live_recent`).
/// Sidebar key of Home, the project of chats that have none.
pub const HOME_KEY: &str = "~home";

/// Sidebar key of a session's project: its folder, or [`HOME_KEY`] for
/// chats without a project — no folder, the home folder itself, Codex's
/// project-less thread folders (`~/Documents/Codex/<date>/<name>`) and the
/// scratch folders of Claude's "This computer" sessions
/// (`<app data>/Claude/scratch-workspaces/<id>/<id>/scratch-…`). A project
/// made inside one of those is a project of its own.
pub fn project_key(path: Option<&str>) -> String {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let Some(p) = path.map(norm).filter(|p| !p.is_empty()) else { return HOME_KEY.into() };
    // Scratch roots and how many folders deep their scratch folders are.
    static HOMES: OnceLock<(Option<String>, Vec<(String, usize)>)> = OnceLock::new();
    let (home, roots) = HOMES.get_or_init(|| {
        let home = dirs::home_dir().map(|h| norm(&h.to_string_lossy()));
        let mut roots: Vec<(String, usize)> = home.iter().map(|h| (format!("{h}/documents/codex/"), 2)).collect();
        roots.extend(dirs::config_dir().map(|c| (format!("{}/claude/scratch-workspaces/", norm(&c.to_string_lossy())), 3)));
        (home, roots)
    });
    let scratch = roots.iter().any(|(r, depth)| p.strip_prefix(r.as_str()).map(|rest| rest.split('/').count() == *depth).unwrap_or(false));
    if home.as_deref() == Some(p.as_str()) || scratch {
        return HOME_KEY.into();
    }
    p
}

/// Back / forward history without the views of session `id`: where `pos`
/// lands (the nearest view before it), and no view twice in a row.
fn without_session(history: Vec<View>, pos: usize, id: &str) -> (Vec<View>, usize) {
    let mut kept: Vec<View> = Vec::with_capacity(history.len());
    let mut at = 0;
    for (i, v) in history.into_iter().enumerate() {
        if v.session_id() == Some(id) || kept.last() == Some(&v) {
            continue;
        }
        kept.push(v);
        if i <= pos {
            at = kept.len() - 1;
        }
    }
    (kept, at)
}

/// The agent's reply `m` stopped at subagents it started that still run:
/// what follows its last words is only them.
pub fn waits_on_subagents(m: &Message) -> bool {
    if m.role != Role::Assistant {
        return false;
    }
    let mut running = false;
    for p in m.parts.iter().rev() {
        match p {
            Part::Tool(t) if t.is_subagent() => running |= matches!(t.status, lary_core::lsf::ToolStatus::Running | lary_core::lsf::ToolStatus::Pending),
            Part::Tool(_) => return false,
            _ => break,
        }
    }
    running
}

pub fn external_active(s: &SessionSummary, live_recent: bool) -> bool {
    if s.external_turn {
        return chrono::Utc::now() - s.updated_at < chrono::Duration::minutes(45);
    }
    live_recent && !matches!(s.origin, AgentKind::ClaudeCode | AgentKind::Codex | AgentKind::OpenCode | AgentKind::Hermes | AgentKind::Pi)
}

/// Save a pasted / dropped image (a `data:` URL) as an attachment file.
pub fn save_data_url(data_url: &str, name: &str) -> anyhow::Result<Part> {
    use base64::Engine;
    let (meta, b64) = data_url.split_once(',').ok_or_else(|| anyhow::anyhow!("bad data url"))?;
    let mime = meta.trim_start_matches("data:").split(';').next().unwrap_or("application/octet-stream").to_string();
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim())?;
    let ext = match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => std::path::Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("bin"),
    };
    let dir = store().root().join("attachments");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.{ext}", new_id()));
    std::fs::write(&path, &bytes)?;
    let path = path.to_string_lossy().to_string();
    if mime.starts_with("image/") {
        Ok(Part::Image { mime: Some(mime), source: MediaSource::Path { path } })
    } else {
        Ok(Part::File { path, mime: Some(mime), text: None })
    }
}

/// Attachment for a local file path (images become image parts).
pub fn attachment_for_path(path: &str) -> Part {
    let lower = path.to_lowercase();
    let mime = [("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("bmp", "image/bmp"), ("svg", "image/svg+xml")]
        .iter()
        .find(|(e, _)| lower.ends_with(&format!(".{e}")))
        .map(|(_, m)| m.to_string());
    match mime {
        Some(m) => Part::Image { mime: Some(m), source: MediaSource::Path { path: path.to_string() } },
        None => Part::File { path: path.to_string(), mime: None, text: None },
    }
}

/// The address to show an image part at: a file in Lary's folder (a
/// picture moved out of a chat, an attachment) loads from disk as it's
/// shown (see `media`); one elsewhere comes inline (a few cached, large
/// files skipped).
pub fn image_src(part: &Part) -> Option<String> {
    use base64::Engine;
    use std::sync::Mutex;
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let Part::Image { mime, source } = part else { return None };
    match source {
        MediaSource::Base64 { data } => Some(format!("data:{};base64,{data}", mime.clone().unwrap_or_else(|| "image/png".into()))),
        MediaSource::Url { url } => Some(url.clone()),
        MediaSource::Path { path } => {
            if let Some(url) = crate::media::url_of(path) {
                return Some(url);
            }
            let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
            if let Some(v) = cache.lock().ok()?.get(path) {
                return Some(v.clone());
            }
            // Never more than a few held (each is a whole picture as text).
            if let Ok(mut c) = cache.lock() {
                if c.len() >= 48 {
                    c.clear();
                }
            }
            let meta = std::fs::metadata(path).ok()?;
            if meta.len() > 12 * 1024 * 1024 {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            let m = mime.clone().unwrap_or_else(|| "image/png".into());
            let url = format!("data:{m};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
            cache.lock().ok()?.insert(path.clone(), url.clone());
            Some(url)
        }
    }
}

/// The name to show for the user: the one in their profile, else git's.
pub fn display_name(cfg: &Config) -> String {
    cfg.profile.name.clone().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(user_name)
}

/// Git's user.name, else the OS user.
pub fn user_name() -> String {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    let git = NAME.get_or_init(|| {
        let mut c = std::process::Command::new("git");
        c.args(["config", "--global", "user.name"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c.output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty())
    });
    if let Some(n) = git {
        return n.clone();
    }
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .map(|u| {
            let mut c = u.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(u)
        })
        .unwrap_or_else(|_| "You".into())
}

/// Accounts that sign in from a folder of their own (Claude Code's
/// `CLAUDE_CONFIG_DIR`, Codex's `CODEX_HOME`): their sessions live there.
pub fn account_homes(cfg: &Config) -> Vec<(AgentKind, PathBuf, String)> {
    cfg.accounts
        .iter()
        .filter_map(|a| match &a.auth {
            AccountAuth::ConfigDir { path } if matches!(a.agent, AgentKind::ClaudeCode | AgentKind::Codex) => Some((a.agent.clone(), PathBuf::from(path), a.id.clone())),
            _ => None,
        })
        .collect()
}

/// `cmd` as typed in a terminal, run as `account` when it signs in from a
/// folder of its own (that folder's variable set first). Keys never go on a
/// command line.
pub fn as_account(agent: &AgentKind, account: Option<&lary_core::Account>, cmd: &str) -> String {
    match (account.map(|a| &a.auth), agent.spec().home_env) {
        (Some(AccountAuth::ConfigDir { path }), Some(var)) => {
            if cfg!(windows) {
                format!("set {var}={path}&& {cmd}")
            } else {
                format!("{var}='{path}' {cmd}")
            }
        }
        _ => cmd.to_string(),
    }
}

/// Whether an account is signed in, and as whom when the agent says.
pub fn signed_in_as(account: &lary_core::Account) -> (bool, Option<String>) {
    let home = dirs::home_dir().unwrap_or_default();
    let dir = match &account.auth {
        AccountAuth::ConfigDir { path } => Some(PathBuf::from(path)),
        AccountAuth::SystemLogin => None,
        _ => return (true, None),
    };
    match account.agent {
        AgentKind::ClaudeCode => {
            let env = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
            let root = dir.clone().or(env.clone()).unwrap_or_else(|| home.join(".claude"));
            let json = if dir.is_some() || env.is_some() { root.join(".claude.json") } else { home.join(".claude.json") };
            let email = std::fs::read_to_string(json).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["oauthAccount"]["emailAddress"].as_str().map(String::from));
            (root.join(".credentials.json").is_file(), email)
        }
        AgentKind::Codex => {
            let root = dir.or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from)).unwrap_or_else(|| home.join(".codex"));
            (root.join("auth.json").is_file(), None)
        }
        _ => (true, None),
    }
}

/// A point where a reply came to rest with its answer given while work it
/// started ran on (kept as `rounds:<message id>`): the parts before `at`
/// are what it did up to then. `resumed`: when it went on again.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Round {
    pub at: usize,
    pub rested: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed: Option<String>,
}

/// The folder an agent's chats run in as an account (the chat's, else the
/// default), where its sessions go: the account's own folder, Lary's folder
/// for it, or None for the agent's default one (your own sign-in).
pub fn account_home(cfg: &Config, agent: &AgentKind, account_id: Option<&str>) -> Option<PathBuf> {
    let acc = cfg.account_for(agent, account_id);
    match acc.map(|a| &a.auth) {
        Some(AccountAuth::ConfigDir { path }) => Some(PathBuf::from(path)),
        _ => lary_agents::request::lary_home(agent, acc),
    }
}

/// A program by its full path, then its arguments, as `open_terminal`'s
/// shell takes them.
fn program_line(program: &std::path::Path, args: &str) -> String {
    if cfg!(windows) {
        format!("\"{}\" {args}", program.display())
    } else {
        format!("'{}' {args}", program.display())
    }
}

pub fn open_terminal(cwd: &str, cmd: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Prefer Windows Terminal, fall back to a classic console.
        let wt = std::process::Command::new("wt.exe").args(["-d", cwd, "cmd", "/K", cmd]).spawn();
        if wt.is_err() {
            std::process::Command::new("cmd")
                .args(["/C", "start", "", "cmd", "/K", cmd])
                .current_dir(cwd)
                .creation_flags(0x0800_0000)
                .spawn()?;
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!("tell application \"Terminal\" to do script \"cd '{cwd}' && {cmd}\"");
        std::process::Command::new("osascript").args(["-e", &script]).spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let line = format!("cd '{cwd}' && {cmd}; exec $SHELL");
        for term in ["x-terminal-emulator", "gnome-terminal", "konsole", "xterm"] {
            if std::process::Command::new(term).args(["-e", "sh", "-c", &line]).spawn().is_ok() {
                return Ok(());
            }
        }
        anyhow::bail!("no terminal emulator found")
    }
}

pub fn sanitize_filename(s: &str) -> String {
    let out: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect();
    let out = out.trim().to_string();
    if out.is_empty() {
        "session".into()
    } else {
        out.chars().take(80).collect()
    }
}

/// A call to Lary's browser tools (`mcp__lary_browser__navigate`,
/// or an ACP agent's "lary_browser: …").
fn is_browser_tool(t: &lary_core::ToolCall) -> bool {
    let n = lary_agents::browser::SERVER_NAME;
    t.name.contains(n) || t.title.as_deref().is_some_and(|x| x.contains(n))
}

pub fn rand_id() -> u64 {
    let id = new_id();
    let mut h: u64 = 1469598103934665603;
    for b in id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

/// "now", "5m", "3h", "2d", "Mar 4".
pub fn rel_time(t: chrono::DateTime<chrono::Utc>) -> String {
    let d = chrono::Utc::now().signed_duration_since(t);
    let s = d.num_seconds();
    if s < 60 {
        "now".into()
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h", s / 3600)
    } else if s < 86_400 * 7 {
        format!("{}d", s / 86_400)
    } else if s < 86_400 * 300 {
        t.format("%b %-d").to_string()
    } else {
        t.format("%b %Y").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chat_area_splits_into_widgets() {
        let chat = |s: &str| Panes::Chat(s.into());
        // One chat split right, then the new place split down: a and a pick
        // beside it, then that pick over another.
        let mut p = chat("a");
        assert!(p.put("a", Panes::Split { across: true, at: 0.5, a: Box::new(chat("a")), b: Box::new(Panes::Pick(1)) }));
        assert!(p.put("pick:1", Panes::Split { across: false, at: 0.5, a: Box::new(Panes::Pick(1)), b: Box::new(Panes::Pick(2)) }));
        assert_eq!(p.keys(), vec!["a", "pick:1", "pick:2"]);
        assert_eq!(p.count(), 3);
        // The top right widget: the right side's top one.
        assert_eq!(p.top_right().as_deref(), Some("pick:1"));
        assert!(p.put("pick:1", chat("b")));
        assert_eq!(p.chats(), vec!["a", "b"]);
        // Sized, swapped, and one taken out: its neighbour takes its room.
        p.set_at("", 0.3);
        assert!(matches!(&p, Panes::Split { at, .. } if (*at - 0.3).abs() < 1e-9));
        assert!(p.swap("b"));
        assert_eq!(p.keys(), vec!["a", "pick:2", "b"]);
        let p = p.take("pick:2").unwrap();
        assert_eq!(p.keys(), vec!["a", "b"]);
        let p = p.take("a").unwrap();
        assert_eq!(p, chat("b"));
        assert_eq!(p.take("b"), None);
    }


    #[test]
    fn chats_without_a_project_go_home() {
        assert_eq!(project_key(None), HOME_KEY);
        assert_eq!(project_key(Some("")), HOME_KEY);
        assert_eq!(project_key(Some("D:\\Work\\App\\")), "d:/work/app");
        let home = dirs::home_dir().unwrap().to_string_lossy().to_string();
        assert_eq!(project_key(Some(&home)), HOME_KEY);
        assert_eq!(project_key(Some(&format!("{home}/Documents/Codex/2026-10-30/fix-login"))), HOME_KEY);
        assert_ne!(project_key(Some(&format!("{home}/projects/app"))), HOME_KEY);
        let app_data = dirs::config_dir().unwrap().to_string_lossy().to_string();
        assert_eq!(project_key(Some(&format!("{app_data}/Claude/scratch-workspaces/a/b/scratch-2026-10-29-4d46fd"))), HOME_KEY);
        // A project made inside a scratch folder is a project.
        assert_ne!(project_key(Some(&format!("{app_data}/Claude/scratch-workspaces/a/b/scratch-2026-01-01-000000/demo"))), HOME_KEY);
    }

    /// A small chat is saved every 3 seconds; a big one a second apart for
    /// each MB of its file, or 30 times as long as a save takes.
    #[test]
    fn a_running_agent_keeps_what_it_started_with() {
        use super::{Moved, Setup};
        let mut chat = Session::new(AgentKind::ClaudeCode, None);
        chat.account_id = Some("a".into());
        chat.model = Some("opus".into());
        let started = Setup::of(&chat);
        assert_eq!(started.moved(&Setup::of(&chat)), None, "as it started");
        // The model card's choices.
        chat.model = Some("sonnet".into());
        assert_eq!(started.moved(&Setup::of(&chat)), Some(Moved::Model));
        chat.model = Some("opus".into());
        assert_eq!(started.moved(&Setup::of(&chat)), None, "picked back: nothing to do");
        chat.effort = Some("high".into());
        assert_eq!(started.moved(&Setup::of(&chat)), Some(Moved::Model));
        chat.effort = None;
        chat.fast = true;
        assert_eq!(started.moved(&Setup::of(&chat)), Some(Moved::Model));
        chat.fast = false;
        chat.ultracode = true;
        assert_eq!(started.moved(&Setup::of(&chat)), Some(Moved::Model));
        chat.ultracode = false;
        // The account comes first: it's whose plan is used.
        chat.account_id = Some("b".into());
        chat.model = Some("sonnet".into());
        assert_eq!(started.moved(&Setup::of(&chat)), Some(Moved::Account));
        // Another harness altogether.
        chat.agent = AgentKind::Codex;
        assert_eq!(started.moved(&Setup::of(&chat)), Some(Moved::Model));
        // Ultracode as the effort it once was is the same switch.
        let mut old = Session::new(AgentKind::ClaudeCode, None);
        old.effort = Some("ultracode".into());
        let mut new = Session::new(AgentKind::ClaudeCode, None);
        new.ultracode = true;
        assert_eq!(Setup::of(&old).moved(&Setup::of(&new)), None);
    }

    #[test]
    fn big_chats_are_saved_less_often() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(save_gap(Duration::from_millis(5), MB / 2), Duration::from_secs(3));
        assert_eq!(save_gap(Duration::from_millis(70), 40 * MB), Duration::from_secs(40));
        assert_eq!(save_gap(Duration::from_secs(1), 2 * MB), Duration::from_secs(30));
        assert_eq!(save_gap(Duration::from_secs(9), 500 * MB), Duration::from_secs(120));
    }

    #[test]
    fn a_deleted_session_leaves_the_history() {
        let a = || View::Agent("a".into());
        let b = || View::Agent("b".into());
        let set = || View::Settings(SettingsTab::General);
        let (h, pos) = without_session(vec![View::Home, a(), set(), b(), a(), set()], 5, "a");
        assert_eq!((h, pos), (vec![View::Home, set(), b(), set()], 3));
        // Back from settings lands before the deleted session.
        let (h, pos) = without_session(vec![View::Home, a(), set()], 2, "a");
        assert_eq!((h, pos), (vec![View::Home, set()], 1));
        // No view twice in a row once it's gone.
        let (h, pos) = without_session(vec![set(), View::Subagent { session: "a".into(), tool: "t".into() }, set()], 2, "a");
        assert_eq!((h, pos), (vec![set()], 0));
    }
}
