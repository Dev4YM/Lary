//! On-disk store for sessions and configuration.
//!
//! Layout (under `%APPDATA%\Lary`, `~/Library/Application Support/Lary`
//! or `~/.local/share/lary`, overridable with `LARY_HOME`):
//!
//! ```text
//! config.json            settings, agents, accounts, providers, workspaces
//! index.json             session summaries for fast listing
//! sessions/<id>.lsf.jsonl
//! imports.json           native session fingerprints already imported
//! worktrees/             default location for agent worktrees
//! accounts/<id>/         isolated config dirs for multi-account CLIs
//! media/<hash>.<ext>     pictures chats hold (screenshots, images), one
//!                        file each, the chats keeping where they are
//! subs/<hash>.jsonl.gz   finished subagents' transcripts, one file each
//!                        (its messages a line each, compressed), the chat
//!                        keeping a digest of it and where it is
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::lsf::{Message, Part, Session, SessionSummary, Sub, ToolCall, LSF_EXT_JSONL};

pub fn data_root() -> PathBuf {
    // `LARRIER_HOME` from before the rename still works.
    for var in ["LARY_HOME", "LARRIER_HOME"] {
        if let Ok(p) = std::env::var(var) {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
    }
    default_root("lary", "Lary")
}

/// `%APPDATA%\<Name>`, `~/Library/Application Support/<Name>` or
/// `~/.local/share/<name>`.
fn default_root(linux: &str, other: &str) -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")));
    base.join(if cfg!(target_os = "linux") { linux } else { other })
}

/// Lary was called Larrier: the first time Lary runs, the folder Larrier
/// kept its data in becomes Lary's. Paths saved inside it (worktrees, the
/// wallpapers and project pictures, the per-account folders) are pointed at
/// the new place, and git worktrees moved with it are repaired. Nothing
/// happens with a folder set by `LARY_HOME` / `LARRIER_HOME`, or once
/// Lary's own folder exists. Returns what moved, for the log, or why the
/// folder couldn't move (on Windows, something still has a file in it open:
/// Larrier, or a terminal in one of its worktrees). Nothing may create
/// Lary's folder before this has moved Larrier's, or Larrier's is left
/// behind.
pub fn migrate_from_larrier() -> Result<Option<String>> {
    if ["LARY_HOME", "LARRIER_HOME"].iter().any(|v| std::env::var(v).is_ok_and(|p| !p.is_empty())) {
        return Ok(None);
    }
    migrate_dir(&default_root("larrier", "Larrier"), &data_root())
}

/// Move `old` to `new` and point the paths saved inside at the new place
/// (see [`migrate_from_larrier`]).
fn migrate_dir(old: &Path, new: &Path) -> Result<Option<String>> {
    if new.exists() || !old.is_dir() {
        return Ok(None);
    }
    // A program that just closed (Larrier after an update, its web view's
    // helpers) lets go of its files within moments.
    let mut tries = 0;
    while let Err(e) = std::fs::rename(old, new) {
        tries += 1;
        if tries == 10 {
            return Err(e).with_context(|| format!("moving {} to {}", old.display(), new.display()));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let (from, to) = (old.display().to_string(), new.display().to_string());
    // As saved in JSON (backslashes doubled on Windows) and with forward
    // slashes.
    let pairs = [
        (from.replace('\\', "\\\\"), to.replace('\\', "\\\\")),
        (from.replace('\\', "/"), to.replace('\\', "/")),
    ];
    let fix = |text: &str| pairs.iter().fold(text.to_string(), |t, (a, b)| t.replace(a.as_str(), b.as_str()));
    for name in ["config.json", "index.json"] {
        let p = new.join(name);
        if let Ok(t) = std::fs::read_to_string(&p) {
            let fixed = fix(&t);
            if fixed != t {
                let _ = std::fs::write(&p, fixed);
            }
        }
    }
    // A session's header line holds where it runs (a worktree's path);
    // its messages are left as they were.
    if let Ok(rd) = std::fs::read_dir(new.join("sessions")) {
        for e in rd.flatten() {
            let Ok(t) = std::fs::read_to_string(e.path()) else { continue };
            let (head, rest) = t.split_once('\n').unwrap_or((t.as_str(), ""));
            let fixed = fix(head);
            if fixed != head {
                let _ = std::fs::write(e.path(), format!("{fixed}\n{rest}"));
            }
        }
    }
    // Worktrees moved with the folder: git finds them again.
    let mut repaired = 0;
    for project in std::fs::read_dir(new.join("worktrees")).into_iter().flatten().flatten() {
        for tree in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
            if tree.path().join(".git").is_file() {
                let ok = std::process::Command::new("git").arg("-C").arg(tree.path()).args(["worktree", "repair"]).output().is_ok_and(|o| o.status.success());
                repaired += ok as usize;
            }
        }
    }
    Ok(Some(format!("moved {from} to {to}; {repaired} worktrees repaired")))
}

/// A deleted chat kept for a while: its row as it was, and when.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Trashed {
    pub summary: SessionSummary,
    pub deleted_at: chrono::DateTime<chrono::Utc>,
}

/// Fingerprint of an imported native session so re-imports update in place.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ImportRecord {
    pub session_id: String,
    /// Source modification time (unix millis) when last imported.
    pub source_mtime: i64,
    #[serde(default)]
    pub source_len: u64,
    /// The native session is driven by Lary itself (we ran the agent or
    /// exported into it); sync must never re-import it as a new session.
    #[serde(default)]
    pub linked: bool,
    /// The user deleted the Lary copy: never import this native session
    /// again (its own files are left untouched).
    #[serde(default)]
    pub deleted: bool,
    /// Version of the importer that produced the session; sessions from an
    /// older one are imported again (see `lary_formats::IMPORTER_VERSION`).
    #[serde(default)]
    pub importer: u32,
}

impl ImportRecord {
    pub fn linked(session_id: impl Into<String>) -> Self {
        ImportRecord { session_id: session_id.into(), linked: true, ..Default::default() }
    }
}

/// Key used for import fingerprints: `<agent-id>:<native-id>`.
pub fn import_key(agent: &crate::AgentKind, native_id: &str) -> String {
    format!("{}:{}", agent.id(), native_id)
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    index: Arc<Mutex<Option<BTreeMap<String, SessionSummary>>>>,
    imports: Arc<Mutex<Option<BTreeMap<String, ImportRecord>>>>,
}

impl Store {
    pub fn open_default() -> Result<Store> {
        Store::open(data_root())
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Store> {
        let root = root.into();
        std::fs::create_dir_all(root.join("sessions")).with_context(|| format!("creating {}", root.display()))?;
        Ok(Store { root, index: Arc::new(Mutex::new(None)), imports: Arc::new(Mutex::new(None)) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    pub fn accounts_dir(&self) -> PathBuf {
        self.root.join("accounts")
    }

    pub fn session_path(&self, id: &str) -> PathBuf {
        self.sessions_dir().join(format!("{id}.{LSF_EXT_JSONL}"))
    }

    // -- config -------------------------------------------------------------

    pub fn load_config(&self) -> Config {
        let p = self.root.join("config.json");
        let mut cfg = match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_else(|e| {
                tracing::error!("config.json is invalid ({e}); using defaults");
                let _ = std::fs::copy(&p, self.root.join("config.invalid.json"));
                Config::default()
            }),
            Err(_) => Config::default(),
        };
        let before = cfg.version;
        cfg.migrate();
        // Written once in this version's form, so what the migration made
        // (accounts and their ids) stays put; what the older Lary wrote
        // is kept beside it.
        if before < cfg.version && p.exists() {
            let _ = std::fs::copy(&p, self.root.join(format!("config.v{before}.json")));
            if let Err(e) = self.save_config(&cfg) {
                tracing::warn!("couldn't save the updated config: {e}");
            }
        }
        cfg
    }

    pub fn save_config(&self, cfg: &Config) -> Result<()> {
        atomic_write(&self.root.join("config.json"), serde_json::to_string_pretty(cfg)?.as_bytes())
    }

    // -- sessions -----------------------------------------------------------

    fn with_index<R>(&self, f: impl FnOnce(&mut BTreeMap<String, SessionSummary>) -> R) -> R {
        let mut guard = self.index.lock().unwrap();
        if guard.is_none() {
            *guard = Some(self.read_index());
        }
        f(guard.as_mut().unwrap())
    }

    fn read_index(&self) -> BTreeMap<String, SessionSummary> {
        let p = self.root.join("index.json");
        if let Ok(t) = std::fs::read_to_string(&p) {
            // An index from before sessions said whether they're Lary's own
            // is made again, once.
            let current = t.trim() == "[]" || t.contains("\"managed\"");
            if let Ok(list) = serde_json::from_str::<Vec<SessionSummary>>(&t).map_err(|_| ()).and_then(|l| if current { Ok(l) } else { Err(()) }) {
                let mut map: BTreeMap<String, SessionSummary> = list.into_iter().map(|s| (s.id.clone(), s)).collect();
                // Drop entries whose files vanished.
                map.retain(|id, _| self.session_path(id).exists());
                return map;
            }
        }
        let map = self.rebuild_index_map();
        self.flush_index(&map);
        map
    }

    fn rebuild_index_map(&self) -> BTreeMap<String, SessionSummary> {
        let mut map = BTreeMap::new();
        if let Ok(rd) = std::fs::read_dir(self.sessions_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                if p.to_string_lossy().ends_with(LSF_EXT_JSONL) {
                    if let Ok(t) = std::fs::read_to_string(&p) {
                        if let Ok(s) = Session::from_jsonl(&t) {
                            map.insert(s.id.clone(), s.summary());
                        }
                    }
                }
            }
        }
        map
    }

    fn flush_index(&self, map: &BTreeMap<String, SessionSummary>) {
        let list: Vec<&SessionSummary> = map.values().collect();
        if let Ok(t) = serde_json::to_string(&list) {
            if let Err(e) = atomic_write(&self.root.join("index.json"), t.as_bytes()) {
                tracing::error!("writing index: {e}");
            }
        }
    }

    pub fn rebuild_index(&self) {
        let map = self.rebuild_index_map();
        self.flush_index(&map);
        *self.index.lock().unwrap() = Some(map);
    }

    /// All session summaries, newest first.
    pub fn list(&self) -> Vec<SessionSummary> {
        let mut v: Vec<SessionSummary> = self.with_index(|m| m.values().cloned().collect());
        v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        v
    }

    pub fn exists(&self, id: &str) -> bool {
        self.session_path(id).exists()
    }

    pub fn load(&self, id: &str) -> Result<Session> {
        let p = self.session_path(id);
        let t = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let mut s = Session::from_jsonl(&t)?;
        drop(t);
        // Pictures and finished subagents' transcripts still inside its
        // file (saved before they had files of their own) go out now, once:
        // the file is written again without them.
        let pictures = self.move_media_out(&mut s.messages);
        let subs = !self.move_subs_out(&mut s.messages).is_empty();
        if pictures || subs {
            if let Err(e) = write_session(&p, &s) {
                tracing::warn!("couldn't rewrite {} without its pictures and subagents' transcripts: {e}", p.display());
            }
        }
        Ok(s)
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        self.save_moving(session).map(|_| ())
    }

    /// Save `session`. Its file never holds a picture or a finished
    /// subagent's transcript: one still inside `session` goes to a file of
    /// its own first. Returns the transcripts that moved, for whoever holds
    /// the chat in memory to let go of them too ([`apply_moved`]).
    pub fn save_moving(&self, session: &Session) -> Result<Vec<Moved>> {
        let light;
        let mut moved = Vec::new();
        let session = if has_inline_media(&session.messages) || session.messages.iter().any(|m| m.tool_calls().any(movable)) {
            // (A copy shares its subagents' transcripts: nothing big is copied.)
            let mut c = session.clone();
            self.move_media_out(&mut c.messages);
            moved = self.move_subs_out(&mut c.messages);
            // What moved is told by the transcript the caller holds (moving
            // a picture out of one makes a copy of it).
            for m in moved.iter_mut() {
                if let Some(t) = session.messages.iter().flat_map(|x| x.tool_calls()).find(|t| t.id == m.tool_id) {
                    if !has_inline_media(&t.subagent) {
                        m.was = t.subagent.clone();
                    }
                }
            }
            light = c;
            &light
        } else {
            session
        };
        write_session(&self.session_path(&session.id), session)?;
        let summary = session.summary();
        self.with_index(|m| {
            m.insert(summary.id.clone(), summary);
            self.flush_index(m);
        });
        Ok(moved)
    }

    /// Save many sessions with a single index flush (bulk import).
    pub fn save_many(&self, sessions: &[Session]) -> Result<()> {
        for s in sessions {
            if has_inline_media(&s.messages) || s.messages.iter().any(|m| m.tool_calls().any(movable)) {
                let mut c = s.clone();
                self.move_media_out(&mut c.messages);
                self.move_subs_out(&mut c.messages);
                write_session(&self.session_path(&s.id), &c)?;
            } else {
                write_session(&self.session_path(&s.id), s)?;
            }
        }
        self.with_index(|m| {
            for s in sessions {
                m.insert(s.id.clone(), s.summary());
            }
            self.flush_index(m);
        });
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let p = self.session_path(id);
        if p.exists() {
            std::fs::remove_file(&p)?;
        }
        self.with_index(|m| {
            m.remove(id);
            self.flush_index(m);
        });
        // Keep a tombstone so sync (and live sync) never bring it back.
        self.with_imports(|m| {
            for r in m.values_mut().filter(|r| r.session_id == id) {
                r.deleted = true;
            }
        });
        self.flush_imports();
        Ok(())
    }

    // -- deleted chats ------------------------------------------------------
    //
    // A deleted chat is kept a while (Settings → Sessions → Deleted): its
    // file moves to `trash/`, with its row and when it was deleted in
    // `trash/index.json`. It can be restored, or deleted for good.

    fn trash_dir(&self) -> PathBuf {
        self.root.join("trash")
    }

    fn trash_file(&self, id: &str) -> PathBuf {
        self.trash_dir().join(format!("{id}.{LSF_EXT_JSONL}"))
    }

    fn read_trash(&self) -> Vec<Trashed> {
        std::fs::read_to_string(self.trash_dir().join("index.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn write_trash(&self, list: &[Trashed]) -> Result<()> {
        std::fs::create_dir_all(self.trash_dir())?;
        atomic_write(&self.trash_dir().join("index.json"), serde_json::to_string(list)?.as_bytes())
    }

    /// The deleted chats kept, the newest deleted first.
    pub fn trashed(&self) -> Vec<Trashed> {
        let mut v: Vec<Trashed> = self.read_trash().into_iter().filter(|t| self.trash_file(&t.summary.id).exists()).collect();
        v.sort_by(|a, b| b.deleted_at.cmp(&a.deleted_at));
        v
    }

    /// Move a chat to the deleted ones (sync and live sync won't bring it
    /// back meanwhile).
    pub fn trash(&self, id: &str) -> Result<()> {
        let from = self.session_path(id);
        let summary = self.with_index(|m| m.get(id).cloned()).or_else(|| self.load(id).ok().map(|s| s.summary()));
        let Some(summary) = summary else { return self.delete(id) };
        std::fs::create_dir_all(self.trash_dir())?;
        if from.exists() {
            std::fs::rename(&from, self.trash_file(id)).with_context(|| format!("moving {} to the deleted chats", from.display()))?;
        }
        self.with_index(|m| {
            m.remove(id);
            self.flush_index(m);
        });
        self.with_imports(|m| {
            for r in m.values_mut().filter(|r| r.session_id == id) {
                r.deleted = true;
            }
        });
        self.flush_imports();
        let mut list = self.read_trash();
        list.retain(|t| t.summary.id != id);
        list.push(Trashed { summary, deleted_at: chrono::Utc::now() });
        self.write_trash(&list)
    }

    /// A deleted chat back where it was.
    pub fn restore(&self, id: &str) -> Result<()> {
        let from = self.trash_file(id);
        std::fs::rename(&from, self.session_path(id)).with_context(|| format!("restoring {}", from.display()))?;
        let s = self.load(id)?;
        self.with_index(|m| {
            m.insert(id.to_string(), s.summary());
            self.flush_index(m);
        });
        self.with_imports(|m| {
            for r in m.values_mut().filter(|r| r.session_id == id) {
                r.deleted = false;
            }
        });
        self.flush_imports();
        let mut list = self.read_trash();
        list.retain(|t| t.summary.id != id);
        self.write_trash(&list)
    }

    /// A deleted chat as it was (to clean up after it before it goes).
    pub fn load_trashed(&self, id: &str) -> Result<Session> {
        let p = self.trash_file(id);
        let t = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        Ok(Session::from_jsonl(&t)?)
    }

    /// Delete a deleted chat for good.
    pub fn purge(&self, id: &str) -> Result<()> {
        let p = self.trash_file(id);
        if p.exists() {
            std::fs::remove_file(&p)?;
        }
        let mut list = self.read_trash();
        list.retain(|t| t.summary.id != id);
        self.write_trash(&list)
    }

    // -- pictures ----------------------------------------------------------
    //
    // A picture a chat holds (an agent's screenshot, an image it read, one
    // pasted) past a few KB is a file of its own in `media/`, named by what's
    // in it (the same picture twice is one file); the chat keeps where it
    // is. So a chat full of screenshots is a small file, light in memory,
    // and the window loads each picture from disk as it's shown.

    pub fn media_dir(&self) -> PathBuf {
        self.root.join("media")
    }

    /// Pictures held inline in `msgs` (in their parts, a tool's results, a
    /// subagent's transcript) go to files of their own. Whether any did.
    pub fn move_media_out(&self, msgs: &mut [crate::lsf::Message]) -> bool {
        let mut moved = false;
        for m in msgs.iter_mut() {
            for p in m.parts.iter_mut() {
                moved |= self.media_part(p);
            }
        }
        moved
    }

    fn media_part(&self, p: &mut crate::lsf::Part) -> bool {
        use crate::lsf::{MediaSource, Part};
        match p {
            Part::Image { mime, source } => {
                let MediaSource::Base64 { data } = source else { return false };
                if data.len() < MEDIA_INLINE_MAX {
                    return false;
                }
                match self.write_media(data, mime.as_deref()) {
                    Some(path) => {
                        *source = MediaSource::Path { path };
                        true
                    }
                    None => false,
                }
            }
            Part::Tool(t) => {
                let mut moved = false;
                for i in t.images.iter_mut() {
                    moved |= self.media_part(i);
                }
                // (Its subagent's transcript is shared: touched only when
                // it holds a picture to move.)
                if has_inline_media(&t.subagent) {
                    moved |= self.move_media_out(&mut t.subagent);
                }
                moved
            }
            _ => false,
        }
    }

    /// A picture's file: written once (an existing one is the same picture).
    fn write_media(&self, data: &str, mime: Option<&str>) -> Option<String> {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let clean: String;
        let data = if data.contains(['\n', '\r', ' ']) {
            clean = data.chars().filter(|c| !c.is_whitespace()).collect();
            clean.as_str()
        } else {
            data
        };
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
        let name: String = Sha256::digest(&bytes).iter().take(16).map(|b| format!("{b:02x}")).collect();
        let ext = match mime.unwrap_or("") {
            m if m.contains("jpeg") || m.contains("jpg") => "jpg",
            m if m.contains("webp") => "webp",
            m if m.contains("gif") => "gif",
            m if m.contains("png") => "png",
            _ => sniff_image(&bytes),
        };
        let path = self.media_dir().join(format!("{name}.{ext}"));
        if !path.exists() {
            atomic_write(&path, &bytes).ok()?;
        }
        Some(path.to_string_lossy().to_string())
    }

    /// Where finished subagents' transcripts are kept, a file each.
    pub fn subs_dir(&self) -> PathBuf {
        self.root.join(SUBS_DIR)
    }

    /// Each finished subagent's transcript in `msgs` goes to a file of its
    /// own, the call keeping its [`digest`](crate::lsf::digest) and where
    /// the file is. A chat's subagents are most of what it weighs (four
    /// fifths of a long one): without them it's small to hold in memory,
    /// quick to open and quick to save, and each transcript is written once,
    /// not again with every save of its chat. Named by what it holds, so the
    /// same transcript is one file however many chats have it (a fork, a
    /// copy). One still running stays where it is, and so does a short one.
    /// Returns what moved.
    pub fn move_subs_out(&self, msgs: &mut [Message]) -> Vec<Moved> {
        let mut todo: Vec<(usize, usize)> = Vec::new();
        for (mi, m) in msgs.iter().enumerate() {
            for (pi, p) in m.parts.iter().enumerate() {
                if matches!(p, Part::Tool(t) if movable(t)) {
                    todo.push((mi, pi));
                }
            }
        }
        if todo.is_empty() {
            return Vec::new();
        }
        let subs: Vec<&Sub> = todo
            .iter()
            .map(|&(mi, pi)| match &msgs[mi].parts[pi] {
                Part::Tool(t) => &t.subagent,
                _ => unreachable!(),
            })
            .collect();
        // Several at a time: a long chat opened for the first time since
        // has a hundred to write.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let names: Vec<Mutex<Option<String>>> = subs.iter().map(|_| Mutex::new(None)).collect();
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 6).min(subs.len());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(sub) = subs.get(i) else { break };
                    *names[i].lock().unwrap() = self.write_sub(sub);
                });
            }
        });
        let names: Vec<Option<String>> = names.into_iter().map(|n| n.into_inner().unwrap()).collect();
        let mut moved = Vec::new();
        for ((mi, pi), at) in todo.into_iter().zip(names) {
            let (Some(at), Part::Tool(t)) = (at, &mut msgs[mi].parts[pi]) else { continue };
            let digest = crate::lsf::digest(t);
            let was = std::mem::replace(&mut t.subagent, digest.clone());
            t.subagent_at = Some(at.clone());
            moved.push(Moved { tool_id: t.id.clone(), was, digest, at });
        }
        moved
    }

    /// Write a transcript to its file (unless it's there already, or too
    /// short to be worth one), returning where it is (`subs/<name>`).
    fn write_sub(&self, sub: &[Message]) -> Option<String> {
        use sha2::{Digest, Sha256};
        use std::io::Write;
        let mut raw = Vec::new();
        for m in sub {
            serde_json::to_writer(&mut raw, m).ok()?;
            raw.push(b'\n');
        }
        if raw.len() < SUB_INLINE_MAX {
            return None;
        }
        let name: String = Sha256::digest(&raw).iter().take(16).map(|b| format!("{b:02x}")).collect();
        let path = self.subs_dir().join(format!("{name}.{SUB_EXT}"));
        if !path.exists() {
            let mut gz = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 5), flate2::Compression::fast());
            gz.write_all(&raw).ok()?;
            let packed = gz.finish().ok()?;
            // (Two calls with the same transcript may write it at once.)
            if atomic_write(&path, &packed).is_err() && !path.exists() {
                return None;
            }
        }
        Some(format!("{SUBS_DIR}/{name}"))
    }

    /// A transcript from its file (`at` as a call's `subagent_at`).
    pub fn read_sub(&self, at: &str) -> Option<Vec<Message>> {
        read_sub_in(&self.root, at)
    }

    /// Every transcript of `msgs` back inside its call (to export a chat
    /// whole, in one file).
    pub fn inline_subs(&self, msgs: &mut [Message]) {
        for m in msgs.iter_mut() {
            for t in m.tool_calls_mut() {
                if let Some(at) = t.subagent_at.take() {
                    match self.read_sub(&at) {
                        Some(sub) => t.subagent = sub.into(),
                        None => t.subagent_at = Some(at),
                    }
                }
            }
        }
    }

    /// Remove pictures and subagents' transcripts no chat refers to any
    /// more (chats in the trash keep theirs). Ones written in the last hour
    /// stay, whoever refers to them: a chat may hold one it hasn't saved
    /// yet. Run after chats are deleted for good.
    pub fn sweep_media(&self) {
        let list = |dir: PathBuf| -> Vec<std::fs::DirEntry> { std::fs::read_dir(dir).map(|rd| rd.flatten().collect()).unwrap_or_default() };
        let (pictures, subs) = (list(self.media_dir()), list(self.subs_dir()));
        if pictures.is_empty() && subs.is_empty() {
            return;
        }
        let (mut used, mut used_subs) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for dir in [self.sessions_dir(), self.trash_dir()] {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for e in rd.flatten() {
                if !e.path().to_string_lossy().ends_with(LSF_EXT_JSONL) {
                    continue;
                }
                // (Unsure what's referred to: nothing is removed.)
                let Ok(t) = std::fs::read_to_string(e.path()) else { return };
                names_after(&t, "media", &mut used);
                names_after(&t, SUBS_DIR, &mut used_subs);
            }
        }
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for (files, used) in [(pictures, &used), (subs, &used_subs)] {
            for e in files {
                let name = e.file_name().to_string_lossy().to_string();
                let stem = name.split('.').next().unwrap_or_default();
                let recent = e.metadata().and_then(|m| m.modified()).map(|t| t > hour_ago).unwrap_or(true);
                if !used.contains(stem) && !recent {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    // -- import fingerprints ------------------------------------------------

    fn with_imports<R>(&self, f: impl FnOnce(&mut BTreeMap<String, ImportRecord>) -> R) -> R {
        let mut guard = self.imports.lock().unwrap();
        if guard.is_none() {
            let p = self.root.join("imports.json");
            let map = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            *guard = Some(map);
        }
        f(guard.as_mut().unwrap())
    }

    /// Sessions that a (non-deleted) import record points to.
    pub fn imported_session_ids(&self) -> std::collections::HashSet<String> {
        self.with_imports(|m| m.values().filter(|r| !r.deleted && !r.session_id.is_empty()).map(|r| r.session_id.clone()).collect())
    }

    pub fn import_record(&self, key: &str) -> Option<ImportRecord> {
        self.with_imports(|m| m.get(key).cloned())
    }

    pub fn set_import_record(&self, key: &str, rec: ImportRecord) {
        self.with_imports(|m| {
            m.insert(key.to_string(), rec);
        });
    }

    pub fn flush_imports(&self) {
        let snapshot = self.with_imports(|m| m.clone());
        if let Ok(t) = serde_json::to_string(&snapshot) {
            let _ = atomic_write(&self.root.join("imports.json"), t.as_bytes());
        }
    }
}

/// A picture held inline past this (base64 characters) goes to a file of
/// its own; a small one (an icon) stays in the chat.
const MEDIA_INLINE_MAX: usize = 16 * 1024;

/// The folder finished subagents' transcripts are kept in.
pub const SUBS_DIR: &str = "subs";
const SUB_EXT: &str = "jsonl.gz";
/// A transcript shorter than this (as JSON) stays inside its chat: a file
/// and a digest for it would save nothing.
const SUB_INLINE_MAX: usize = 6 * 1024;

/// A finished subagent's transcript that went to a file of its own.
pub struct Moved {
    /// The call that started the subagent.
    pub tool_id: String,
    /// The transcript that was written: the very one (see [`Sub::same`]).
    pub was: Sub,
    /// What the call holds in its place, and where the file is.
    pub digest: Sub,
    pub at: String,
}

/// Whether `t` holds a subagent's transcript that can be a file of its own:
/// a whole one, of a subagent that's done.
fn movable(t: &ToolCall) -> bool {
    t.subagent_at.is_none() && !t.subagent.is_empty() && !crate::lsf::is_digest(&t.subagent) && !t.is_active() && !crate::lsf::any_active(&t.subagent)
}

/// Let go of the transcripts `moved` names in a chat held in memory: each
/// call still holding the very transcript that was written keeps its digest
/// and where the file is instead. One that changed since stays (the next
/// save writes it again). Returns whether anything changed.
pub fn apply_moved(msgs: &mut [Message], moved: Vec<Moved>) -> bool {
    let mut any = false;
    for m in moved {
        if let Some(t) = msgs.iter_mut().rev().flat_map(|x| x.tool_calls_mut()).find(|t| t.id == m.tool_id) {
            if t.subagent_at.is_none() && t.subagent.same(&m.was) {
                t.subagent = m.digest;
                t.subagent_at = Some(m.at);
                any = true;
            }
        }
    }
    any
}

fn sub_file(root: &Path, at: &str) -> Option<PathBuf> {
    let name = at.strip_prefix(SUBS_DIR)?.strip_prefix('/')?;
    (name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())).then(|| root.join(SUBS_DIR).join(format!("{name}.{SUB_EXT}")))
}

fn read_sub_in(root: &Path, at: &str) -> Option<Vec<Message>> {
    use std::io::Read;
    let file = std::fs::File::open(sub_file(root, at)?).ok()?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::io::BufReader::new(file)).read_to_string(&mut text).ok()?;
    Some(text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect())
}

/// A subagent's transcript from its file in Lary's folder (`at` as a call's
/// `subagent_at`); `None` when the file is gone.
pub fn read_sub(at: &str) -> Option<Vec<Message>> {
    read_sub_in(&data_root(), at)
}

/// Put a call's transcript back inside it from its file: before the
/// subagent it belongs to goes on (its new steps are added to it).
pub fn bring_sub_back(t: &mut ToolCall) {
    if let Some(at) = t.subagent_at.take() {
        t.subagent = read_sub(&at).map(Sub::from).unwrap_or_default();
    }
}

/// Before a call inside a subagent's transcript is changed: if that
/// transcript is a file of its own by now (the chat holding its digest, in
/// which the call is found in short), it comes back first.
pub fn bring_back_around(msgs: &mut [Message], id: &str) {
    for _ in 0..8 {
        let Some(path) = crate::lsf::find_tool_path(msgs, id) else { return };
        let moved = (1..path.len()).find(|n| crate::lsf::tool_at_path_mut(msgs, &path[..*n]).is_some_and(|t| t.subagent_at.is_some()));
        let Some(n) = moved else { return };
        if let Some(t) = crate::lsf::tool_at_path_mut(msgs, &path[..n]) {
            bring_sub_back(t);
        }
    }
}

/// Write a session's file as it goes (to a file beside it, then in its
/// place): no copy of it as text is held in memory.
fn write_session(path: &Path, session: &Session) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    {
        let file = std::fs::File::create(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
        let mut out = std::io::BufWriter::with_capacity(1 << 16, file);
        session.write_jsonl(&mut out)?;
        use std::io::Write;
        out.flush()?;
    }
    replace_file(&tmp, path)
}

/// Whether `msgs` hold a picture inline that should be a file of its own.
fn has_inline_media(msgs: &[crate::lsf::Message]) -> bool {
    use crate::lsf::{MediaSource, Part};
    fn part(p: &Part) -> bool {
        match p {
            Part::Image { source: MediaSource::Base64 { data }, .. } => data.len() >= MEDIA_INLINE_MAX,
            Part::Tool(t) => t.images.iter().any(part) || has_inline_media(&t.subagent),
            _ => false,
        }
    }
    msgs.iter().any(|m| m.parts.iter().any(part))
}

/// The kind of picture `bytes` are, by their first bytes.
fn sniff_image(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xFF, 0xD8, ..] => "jpg",
        [b'G', b'I', b'F', ..] => "gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        _ => "png",
    }
}

/// The files of folder `dir` (`media`, `subs`) that `text` names: each is
/// named by 32 hex digits.
fn names_after(text: &str, dir: &str, out: &mut std::collections::HashSet<String>) {
    for (i, _) in text.match_indices(dir) {
        let rest = &text[i + dir.len()..];
        let rest = rest.trim_start_matches(['\\', '/']);
        let name: String = rest.chars().take(32).collect();
        if name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
            out.insert(name);
        }
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    replace_file(&tmp, path)
}

/// Put the finished file `tmp` in `path`'s place.
fn replace_file(tmp: &Path, path: &Path) -> Result<()> {
    // On Windows rename fails if the target is momentarily locked; retry.
    let mut last = None;
    for _ in 0..5 {
        match std::fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
    let _ = std::fs::remove_file(tmp);
    Err(last.map(anyhow::Error::from).unwrap_or_else(|| anyhow::anyhow!("rename failed")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::AgentKind;
    use crate::lsf::Message;

    #[test]
    fn larriers_folder_becomes_larys_with_its_paths() {
        let base = std::env::temp_dir().join(format!("lary-migrate-{}", crate::lsf::new_id()));
        let (old, new) = (base.join("Larrier"), base.join("Lary"));
        std::fs::create_dir_all(old.join("sessions")).unwrap();
        let o = old.display().to_string();
        let esc = |p: &str| p.replace('\\', "\\\\");
        std::fs::write(old.join("config.json"), format!(r#"{{"home_bg":{{"image":"{}"}}}}"#, esc(&format!("{o}/wallpapers/a.png")))).unwrap();
        let head = format!(r#"{{"kind":"session","environment":{{"type":"worktree","path":"{}"}}}}"#, esc(&format!("{o}/worktrees/web/agent-1")));
        let msg = format!(r#"{{"kind":"message","text":"{}"}}"#, esc(&o));
        std::fs::write(old.join("sessions/s.lsf.jsonl"), format!("{head}\n{msg}\n")).unwrap();

        assert!(migrate_dir(&old, &new).unwrap().is_some());
        assert!(!old.exists() && new.join("config.json").exists());
        let n = new.display().to_string();
        let config = std::fs::read_to_string(new.join("config.json")).unwrap();
        assert!(config.contains(&esc(&format!("{n}/wallpapers/a.png"))), "{config}");
        let session = std::fs::read_to_string(new.join("sessions/s.lsf.jsonl")).unwrap();
        let (h, rest) = session.split_once('\n').unwrap();
        assert!(h.contains(&esc(&format!("{n}/worktrees"))), "{h}");
        assert!(rest.contains(&esc(&o)), "messages stay as they were");
        // Once Lary's folder is there, nothing moves again.
        std::fs::create_dir_all(&old).unwrap();
        assert!(migrate_dir(&old, &new).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Deleting keeps a chat aside (out of the list, its import held off),
    /// restoring brings it back as it was, and purging removes it for good.
    #[test]
    fn deleted_chats_are_kept_aside_until_purged() {
        let base = std::env::temp_dir().join(format!("lary-trash-{}", crate::lsf::new_id()));
        let store = Store::open(&base).unwrap();
        let mut s = Session::new(crate::AgentKind::ClaudeCode, None);
        s.title = "Keep me".into();
        s.push(Message::user_text("hello"));
        store.save(&s).unwrap();
        store.set_import_record("claude-code:n1", ImportRecord { session_id: s.id.clone(), ..Default::default() });
        store.trash(&s.id).unwrap();
        assert!(store.list().iter().all(|x| x.id != s.id) && !store.exists(&s.id));
        assert!(store.import_record("claude-code:n1").unwrap().deleted, "sync leaves it alone meanwhile");
        let t = store.trashed();
        assert_eq!((t.len(), t[0].summary.title.as_str()), (1, "Keep me"));
        store.restore(&s.id).unwrap();
        assert!(store.list().iter().any(|x| x.id == s.id) && store.load(&s.id).unwrap().messages.len() == 1);
        assert!(!store.import_record("claude-code:n1").unwrap().deleted && store.trashed().is_empty());
        store.trash(&s.id).unwrap();
        store.purge(&s.id).unwrap();
        assert!(store.trashed().is_empty() && !store.exists(&s.id) && store.load_trashed(&s.id).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// An index from before sessions said whether they're Lary's own is
    /// made again: a synced session isn't, one started in Lary is.
    #[test]
    fn an_old_index_learns_which_sessions_are_larys() {
        let base = std::env::temp_dir().join(format!("lary-index-{}", crate::lsf::new_id()));
        let store = Store::open(&base).unwrap();
        let mut synced = Session::new(crate::AgentKind::ClaudeCode, None);
        synced.origin.imported_at = Some(chrono::Utc::now());
        store.save(&synced).unwrap();
        let mine = Session::new(crate::AgentKind::Codex, None);
        store.save(&mine).unwrap();
        let old = std::fs::read_to_string(base.join("index.json")).unwrap().replace(",\"managed\":true", "").replace(",\"managed\":false", "");
        assert!(!old.contains("managed"));
        std::fs::write(base.join("index.json"), old).unwrap();
        let list = Store::open(&base).unwrap().list();
        let managed = |id: &str| list.iter().find(|x| x.id == id).map(|x| x.managed);
        assert_eq!((managed(&synced.id), managed(&mine.id)), (Some(false), Some(true)));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn a_larrier_folder_in_use_stays_until_it_is_free() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = std::env::temp_dir().join(format!("lary-migrate-{}", crate::lsf::new_id()));
        let (old, new) = (base.join("Larrier"), base.join("Lary"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.json"), "{}").unwrap();
        // Larrier still running, holding a file of its folder open.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(old.join("config.json")).unwrap();
        assert!(migrate_dir(&old, &new).is_err());
        assert!(old.join("config.json").exists() && !new.exists(), "nothing half moved, and no empty folder for Lary");
        drop(held);
        assert!(migrate_dir(&old, &new).unwrap().is_some());
        assert!(!old.exists() && new.join("config.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_list_delete() {
        let dir = std::env::temp_dir().join(format!("lary-test-{}", crate::lsf::new_id()));
        let store = Store::open(&dir).unwrap();
        let mut s = Session::new(AgentKind::Codex, None);
        s.push(Message::user_text("hello"));
        store.save(&s).unwrap();
        assert_eq!(store.list().len(), 1);
        let back = store.load(&s.id).unwrap();
        assert_eq!(back.messages.len(), 1);
        // Index survives a fresh handle.
        let store2 = Store::open(&dir).unwrap();
        assert_eq!(store2.list().len(), 1);
        store2.delete(&s.id).unwrap();
        assert!(store2.list().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A picture a chat holds (here a subagent's screenshot) is a file of its
    /// own: the chat's file keeps where it is, the same picture twice is
    /// one file, a small one stays inline, and an old file loses its
    /// pictures the first time it's opened.
    #[test]
    fn pictures_are_files_of_their_own() {
        use crate::lsf::{MediaSource, Part, ToolCall};
        use base64::Engine;
        let dir = std::env::temp_dir().join(format!("lary-test-{}", crate::lsf::new_id()));
        let store = Store::open(&dir).unwrap();
        let mut png = vec![0x89, b'P', b'N', b'G'];
        png.extend(std::iter::repeat_n(7u8, 40_000));
        let big = base64::engine::general_purpose::STANDARD.encode(&png);
        let img = |data: &str| Part::Image { mime: Some("image/png".into()), source: MediaSource::Base64 { data: data.to_string() } };
        let mut shot = ToolCall::new("t2", "screenshot", serde_json::json!({}));
        shot.images = vec![img(&big), img(&big)];
        let mut task = ToolCall::new("t1", "Task", serde_json::json!({}));
        task.subagent = vec![Message::new(crate::lsf::Role::Assistant, vec![Part::Tool(shot)])].into();
        let mut s = Session::new(AgentKind::ClaudeCode, None);
        s.push(Message::new(crate::lsf::Role::Assistant, vec![Part::Tool(task), img("iVBORw0KGgo=")]));
        // Written as it was before pictures had files of their own.
        crate::store::atomic_write(&store.session_path(&s.id), s.to_jsonl().as_bytes()).unwrap();
        let back = store.load(&s.id).unwrap();
        let on_disk = std::fs::read_to_string(store.session_path(&s.id)).unwrap();
        assert!(!on_disk.contains(&big[..64]), "the file was written again without the picture");
        let Part::Tool(task) = &back.messages[0].parts[0] else { panic!() };
        let Part::Tool(shot) = &task.subagent[0].parts[0] else { panic!() };
        let paths: Vec<&str> = shot.images.iter().map(|p| match p { Part::Image { source: MediaSource::Path { path }, .. } => path.as_str(), _ => panic!("still inline") }).collect();
        assert_eq!(paths[0], paths[1]);
        assert_eq!(std::fs::read(paths[0]).unwrap(), png);
        assert!(matches!(&back.messages[0].parts[1], Part::Image { source: MediaSource::Base64 { .. }, .. }), "a small one stays");
        assert_eq!(std::fs::read_dir(store.media_dir()).unwrap().count(), 1);
        // Saving a chat holding one inline: the file never has it.
        let mut s2 = Session::new(AgentKind::ClaudeCode, None);
        s2.push(Message::new(crate::lsf::Role::Assistant, vec![img(&big)]));
        store.save(&s2).unwrap();
        assert!(!std::fs::read_to_string(store.session_path(&s2.id)).unwrap().contains(&big[..64]));
        // A picture a chat refers to stays when unused ones are swept.
        store.sweep_media();
        assert!(std::path::Path::new(paths[0]).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A finished subagent's transcript is a file of its own: the chat's
    /// file and the chat in memory keep a digest of it (what its card
    /// shows, the files it changed, the work it started), it reads back
    /// whole, one still running stays inside, and it's kept while a chat
    /// names it.
    #[test]
    fn a_finished_subagents_transcript_is_a_file_of_its_own() {
        use crate::lsf::{digest, is_digest, FileDiff, Part, Role, ToolCall, ToolStatus};
        let dir = std::env::temp_dir().join(format!("lary-test-{}", crate::lsf::new_id()));
        let store = Store::open(&dir).unwrap();
        let long = "the subagent's own words, a long way from short ".repeat(400);
        let transcript = |id: &str| {
            let mut edit = ToolCall::new(format!("{id}-edit"), "Edit", serde_json::json!({"file_path": "/r/a.rs"}));
            edit.status = ToolStatus::Completed;
            edit.diffs = vec![FileDiff { path: "/r/a.rs".into(), old_text: None, new_text: None, unified: None, added: 3, removed: 1 }];
            let mut shell = ToolCall::new(format!("{id}-bg"), "Bash", serde_json::json!({"command": "npm run dev", "run_in_background": true}));
            shell.status = ToolStatus::Completed;
            shell.output = Some("ready on :3000".into());
            let mut m = Message::new(Role::Assistant, vec![Part::Text { text: long.clone() }, Part::Tool(edit), Part::Tool(shell), Part::Text { text: "All done.\nThree files reviewed.".into() }]);
            m.model = Some("claude-haiku-5-5".into());
            vec![m]
        };
        let mut done = ToolCall::new("task-done", "Task", serde_json::json!({"description": "Review"}));
        done.status = ToolStatus::Completed;
        done.subagent = transcript("d").into();
        let mut running = ToolCall::new("task-running", "Task", serde_json::json!({"description": "Still at it"}));
        running.subagent = transcript("r").into();
        let mut short = ToolCall::new("task-short", "Task", serde_json::json!({}));
        short.status = ToolStatus::Completed;
        short.subagent = vec![Message::new(Role::Assistant, vec![Part::Text { text: "ok".into() }])].into();
        let mut s = Session::new(AgentKind::ClaudeCode, None);
        s.push(Message::new(Role::Assistant, vec![Part::Tool(done), Part::Tool(running), Part::Tool(short)]));
        let before = s.diff_stats();
        // Saved: the file has the digest, the chat in memory lets go too.
        let moved = store.save_moving(&s).unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].tool_id, "task-done");
        let on_disk = std::fs::read_to_string(store.session_path(&s.id)).unwrap();
        assert_eq!(on_disk.matches(&long[..48]).count(), 400, "the finished one's words left the file, the running one's are still in it");
        assert!(apply_moved(&mut s.messages, moved));
        let calls: Vec<&ToolCall> = s.messages[0].tool_calls().collect();
        let (done, running, short) = (calls[0], calls[1], calls[2]);
        assert!(is_digest(&done.subagent) && done.subagent_at.as_deref().is_some_and(|a| a.starts_with("subs/")));
        assert!(!is_digest(&running.subagent) && running.subagent_at.is_none());
        assert!(!is_digest(&short.subagent) && short.subagent_at.is_none(), "a short one stays inside");
        // What's shown of it is all there.
        assert_eq!(done.subagent_steps(), 2);
        assert_eq!(crate::lsf::activity_line(&done.subagent, true).as_deref(), Some("Three files reviewed."));
        assert_eq!(done.subagent[0].model.as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(s.diff_stats(), before, "its changes still count");
        assert!(crate::lsf::find_tool_path(&s.messages, "d-bg").is_some(), "the work it started is still found");
        assert_eq!(digest(done), done.subagent, "a digest's digest is itself");
        // The transcript reads back whole.
        let back = store.read_sub(done.subagent_at.as_deref().unwrap()).unwrap();
        assert_eq!(back, transcript("d").into_iter().map(|mut m| { m.id = back[0].id.clone(); m.created_at = back[0].created_at; m }).collect::<Vec<_>>());
        // Loaded again: the same, and nothing is written twice.
        let again = store.load(&s.id).unwrap();
        assert_eq!(again.messages[0].tool_calls().next().unwrap().subagent_at, done.subagent_at);
        assert_eq!(std::fs::read_dir(store.subs_dir()).unwrap().count(), 1);
        // Exported whole: back inside.
        let mut whole = again.clone();
        store.inline_subs(&mut whole.messages);
        assert_eq!(whole.messages[0].tool_calls().next().unwrap().subagent.len(), 1);
        assert!(whole.messages[0].tool_calls().next().unwrap().subagent_at.is_none());
        // Kept while a chat names it; gone once none does (and it's old).
        store.sweep_media();
        assert_eq!(std::fs::read_dir(store.subs_dir()).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A config an older Lary wrote is saved once in today's form, with
    /// the old file kept beside it, so the accounts it became keep their ids.
    #[test]
    fn migrated_config_is_saved_once() {
        let dir = std::env::temp_dir().join(format!("lary-test-{}", crate::lsf::new_id()));
        let store = Store::open(&dir).unwrap();
        let old = r#"{"version": 3, "agents": [{"kind": "codex", "endpoints": [{"id": "e1", "name": "Local", "kind": "open_ai_compatible", "base_url": "http://localhost:8000/v1"}]}]}"#;
        std::fs::write(dir.join("config.json"), old).unwrap();
        let first = store.load_config();
        assert_eq!(std::fs::read_to_string(dir.join("config.v3.json")).unwrap(), old);
        let saved = std::fs::read_to_string(dir.join("config.json")).unwrap();
        assert!(saved.contains(&format!("\"version\": {}", crate::config::CONFIG_VERSION)) && !saved.contains("endpoints"), "{saved}");
        let again = store.load_config();
        assert_eq!(first.accounts, again.accounts, "the same accounts, ids included");
        let _ = std::fs::remove_dir_all(dir);
    }
}
