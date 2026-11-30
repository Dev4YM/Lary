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
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::lsf::{Session, SessionSummary, LSF_EXT_JSONL};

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
        // Pictures still inside its file (saved before they went to files of
        // their own) go out now, once: the file is written again without them.
        if self.move_media_out(&mut s.messages) {
            if let Err(e) = atomic_write(&p, s.to_jsonl().as_bytes()) {
                tracing::warn!("couldn't rewrite {} without its pictures: {e}", p.display());
            }
        }
        Ok(s)
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        // Never a picture inside the file: one still inline goes to its own.
        let light;
        let session = if has_inline_media(&session.messages) {
            let mut c = session.clone();
            self.move_media_out(&mut c.messages);
            light = c;
            &light
        } else {
            session
        };
        atomic_write(&self.session_path(&session.id), session.to_jsonl().as_bytes())?;
        let summary = session.summary();
        self.with_index(|m| {
            m.insert(summary.id.clone(), summary);
            self.flush_index(m);
        });
        Ok(())
    }

    /// Save many sessions with a single index flush (bulk import).
    pub fn save_many(&self, sessions: &[Session]) -> Result<()> {
        for s in sessions {
            if has_inline_media(&s.messages) {
                let mut c = s.clone();
                self.move_media_out(&mut c.messages);
                atomic_write(&self.session_path(&s.id), c.to_jsonl().as_bytes())?;
            } else {
                atomic_write(&self.session_path(&s.id), s.to_jsonl().as_bytes())?;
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
                moved | self.move_media_out(&mut t.subagent)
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

    /// Pictures no chat (nor a deleted one, still restorable) refers to any
    /// more go; one written in the last hour stays (a chat may be about to
    /// be saved with it).
    pub fn sweep_media(&self) {
        let Ok(rd) = std::fs::read_dir(self.media_dir()) else { return };
        let files: Vec<_> = rd.flatten().collect();
        if files.is_empty() {
            return;
        }
        let mut used = std::collections::HashSet::new();
        for dir in [self.sessions_dir(), self.trash_dir()] {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for e in rd.flatten() {
                if !e.path().to_string_lossy().ends_with(LSF_EXT_JSONL) {
                    continue;
                }
                let Ok(t) = std::fs::read_to_string(e.path()) else { return };
                media_names(&t, &mut used);
            }
        }
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for e in files {
            let stem = e.path().file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let recent = e.metadata().and_then(|m| m.modified()).map(|t| t > hour_ago).unwrap_or(true);
            if !used.contains(&stem) && !recent {
                let _ = std::fs::remove_file(e.path());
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

/// The pictures (their file names, without extension) a chat's text refers
/// to: `media` then a separator, then 32 hex digits.
fn media_names(text: &str, out: &mut std::collections::HashSet<String>) {
    for (i, _) in text.match_indices("media") {
        let rest = &text[i + "media".len()..];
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
    // On Windows rename fails if the target is momentarily locked; retry.
    let mut last = None;
    for _ in 0..5 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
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
        task.subagent = vec![Message::new(crate::lsf::Role::Assistant, vec![Part::Tool(shot)])];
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
