//! Files of Lary's own folder the window shows as they are (pictures moved
//! out of chats, attachments, a profile photo): served from disk through
//! Lary's protocol as they're shown, never copied into memory as text.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use dioxus::desktop::wry::http::{header, Response};

/// Where the window loads them from (on Windows the protocol is an
/// `http://lary.localhost/` address).
pub fn base() -> &'static str {
    if cfg!(windows) {
        "http://lary.localhost/data/"
    } else {
        "lary://localhost/data/"
    }
}

/// The address the window shows `path` at, when it's in Lary's folder.
pub fn url_of(path: &str) -> Option<String> {
    let root = crate::state::store().root().to_path_buf();
    let rel = Path::new(path).strip_prefix(&root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| encode(&c.as_os_str().to_string_lossy())).collect();
    (!parts.is_empty()).then(|| format!("{}{}", base(), parts.join("/")))
}

/// The file an address of [`url_of`] stands for.
pub fn path_of(url: &str) -> Option<PathBuf> {
    let rel = url.strip_prefix(base())?;
    file_at(rel)
}

/// `rel` (as the window asks for it) in Lary's folder: never above it.
fn file_at(rel: &str) -> Option<PathBuf> {
    let mut p = crate::state::store().root().to_path_buf();
    for seg in rel.split('/') {
        let seg = decode(seg)?;
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['\\', ':']) {
            return None;
        }
        p.push(seg);
    }
    p.is_file().then_some(p)
}

/// The window's request for one (`rel`: after `data/`): the file, read
/// from disk. Only pictures, only in Lary's folder.
pub fn serve(rel: &str) -> Response<Cow<'static, [u8]>> {
    let not_found = || Response::builder().status(404).body(Cow::Borrowed(&b""[..])).unwrap_or_default();
    let Some(path) = file_at(rel) else { return not_found() };
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        _ => return not_found(),
    };
    let Ok(bytes) = std::fs::read(&path) else { return not_found() };
    // Pictures moved out of chats are named by what's in them: never change.
    let cache = if rel.starts_with("media/") { "max-age=31536000, immutable" } else { "no-cache" };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, cache)
        .body(Cow::Owned(bytes))
        .unwrap_or_default()
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_round_trip_and_never_leave_the_folder() {
        assert_eq!(super::decode(&super::encode("shot 1 (ü).png")).as_deref(), Some("shot 1 (ü).png"));
        assert!(super::file_at("../config.json").is_none());
        assert!(super::file_at("media/..%2F..%2Fx").is_none());
        assert!(super::file_at("a/C%3A%5Cx").is_none());
    }
}
