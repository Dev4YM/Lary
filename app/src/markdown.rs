//! Markdown → safe HTML for transcript rendering, with highlighted,
//! copyable code blocks and links: a page's address (written as a link or
//! bare), and files and folders, each with an icon of its kind.

use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd};

use crate::highlight;

/// Styles for the code blocks produced by [`to_html`].
pub const CSS: &str = r#"
.code-block { margin: 6px 0 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--card); overflow: hidden; }
.code-block .code-head { display: flex; align-items: center; justify-content: space-between; height: 28px; padding: 0 6px 0 10px; border-bottom: 1px solid var(--border); font-size: 11px; color: var(--fg-3); user-select: none; }
.code-block .code-lang { font-family: var(--mono); text-transform: lowercase; }
.code-block .code-copy { width: 24px; height: 22px; display: inline-flex; align-items: center; justify-content: center; border-radius: 5px; color: var(--fg-3); background: none; border: none; cursor: pointer; opacity: 0; transition: opacity .12s, color .12s; }
.code-block .code-copy.done { opacity: 1; color: var(--green); }
.code-block:hover .code-copy { opacity: 1; }
.code-block .code-copy:hover { background: var(--hover); color: var(--fg-2); }
.md .code-block pre { margin: 0; border: none; border-radius: 0; background: transparent; padding: 8px 12px; overflow-x: auto; }
.md .code-block pre code { font-family: var(--mono); font-size: var(--fs-code, 12px); line-height: var(--lh-code, 19px); background: none; padding: 0; white-space: pre; }
"#;


pub fn to_html(src: &str) -> String {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    let sanitized = Parser::new_ext(src, opts).map(|ev| match ev {
        // Never let agent output inject markup or scripts into the window.
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
            let safe = sanitize_url(&dest_url);
            Event::Start(Tag::Link { link_type, dest_url: CowStr::from(safe), title, id })
        }
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let safe = local_image(&dest_url).unwrap_or_else(|| sanitize_url(&dest_url));
            Event::Start(Tag::Image { link_type, dest_url: CowStr::from(safe), title, id })
        }
        other => other,
    });

    // Replace each code block with our own (escaped / highlighted) markup.
    // This runs after sanitizing, so the only raw HTML that reaches the
    // output is what we generate here.
    let mut events: Vec<Event> = Vec::new();
    let mut code: Option<(String, String)> = None; // (info, text)
    let mut in_link = 0usize;
    // Text outside links, as one piece (the parser can hand it over in
    // several), so a page's address written bare is found whole.
    let mut plain = String::new();
    fn flush(plain: &mut String, events: &mut Vec<Event<'_>>) {
        if !plain.is_empty() {
            autolink(&std::mem::take(plain), events);
        }
    }
    for ev in sanitized {
        if !matches!(ev, Event::Text(_)) || code.is_some() || in_link > 0 {
            flush(&mut plain, &mut events);
        }
        match ev {
            Event::Text(t) if code.is_none() && in_link == 0 => plain.push_str(&t),
            Event::Start(Tag::Link { dest_url, title, .. }) if code.is_none() => {
                in_link += 1;
                events.push(Event::Html(CowStr::from(link_open(&dest_url, &title))));
            }
            Event::End(TagEnd::Link) if code.is_none() => {
                in_link = in_link.saturating_sub(1);
                events.push(Event::Html(CowStr::from("</a>")));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let info = match kind {
                    CodeBlockKind::Fenced(i) => i.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((info, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((info, text)) = code.take() {
                    events.push(Event::Html(CowStr::from(code_block(&info, &text))));
                }
            }
            Event::Text(t) if code.is_some() => {
                if let Some((_, buf)) = code.as_mut() {
                    buf.push_str(&t);
                }
            }
            other => {
                if code.is_none() {
                    events.push(other);
                }
            }
        }
    }
    flush(&mut plain, &mut events);
    let mut out = String::with_capacity(src.len() * 3 / 2);
    html::push_html(&mut out, events.into_iter());
    out
}

/// A link's opening tag (and icon). A page opens in the browser; a file or
/// folder (`src/a.rs`, `src/a.rs:12`, `C:\x\y.json`, `file:///…`) in the
/// side panel, from the chat's folder. Only some have an icon: files and
/// folders by their kind, a pull request, issue or commit.
fn link_open(dest: &str, title: &str) -> String {
    let d = dest.trim();
    let lower = d.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        let tip = if title.is_empty() { d } else { title };
        let icon = web_icon(d).map(|(n, c)| svg(n, c)).unwrap_or_default();
        return format!("<a class=\"ln ln-web\" href=\"{}\" title=\"{}\">{icon}", attr(d), attr(tip));
    }
    if let Some((path, line)) = file_dest(d) {
        let (name, class) = file_icon(&path);
        let tip = match line {
            Some(l) => format!("{path}:{l}"),
            None => path.clone(),
        };
        let line_attr = line.map(|l| format!(" data-line=\"{l}\"")).unwrap_or_default();
        return format!("<a class=\"ln ln-file\" role=\"link\" tabindex=\"0\" data-path=\"{}\"{line_attr} title=\"{}\">{}", attr(&path), attr(&tip), svg(name, class));
    }
    // Anything else (an anchor, another program's address): its words.
    format!("<a class=\"ln\" title=\"{}\">", attr(d))
}

/// A file or folder a link points at: its path and line, if it names one.
fn file_dest(d: &str) -> Option<(String, Option<u32>)> {
    let raw = if d.to_ascii_lowercase().starts_with("file://") {
        lary_formats::util::file_url_path(d)
    } else if d.is_empty() || d.contains("://") || d.starts_with('#') || d.starts_with('?') || d.to_ascii_lowercase().starts_with("data:") {
        return None;
    } else {
        percent_decode(d)
    };
    // `#L12` (or `#L12-L20`) after the path.
    let (raw, mut line) = match raw.rsplit_once("#L") {
        Some((p, l)) => (p.to_string(), l.split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse().ok())),
        None => (raw, None),
    };
    // `:12` or `:12:4` after the path (a drive's colon stays).
    let mut p = raw.trim().to_string();
    let mut nums = Vec::new();
    while let Some((head, tail)) = p.rsplit_once(':') {
        if nums.len() < 2 && head.len() > 1 && !tail.is_empty() && tail.len() <= 7 && tail.bytes().all(|b| b.is_ascii_digit()) {
            nums.push(tail.parse::<u32>().ok()?);
            p = head.to_string();
        } else {
            break;
        }
    }
    if line.is_none() {
        line = nums.last().copied();
    }
    if p.is_empty() || p.chars().any(|c| matches!(c, '<' | '>' | '|' | '"' | '*' | '?') || c.is_control()) {
        return None;
    }
    Some((p, line))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// The icon (Lucide name, color class) of a file or folder by its kind.
fn file_icon(path: &str) -> (&'static str, &'static str) {
    if path.ends_with('/') || path.ends_with('\\') {
        return ("folder", "t-dir");
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "json" | "jsonc" | "json5" | "jsonl" | "yaml" | "yml" | "toml" | "xml" | "ini" | "lock" | "env" | "conf" | "cfg" | "plist" | "props" | "csproj" => ("braces", "t-conf"),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "java" | "kt" | "swift" | "rb" | "php" | "lua" | "dart"
        | "scala" | "sh" | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd" | "sql" | "vue" | "svelte" | "html" | "htm" | "css" | "scss" | "less" | "zig" | "ex" | "exs"
        | "erl" | "hs" | "ml" | "r" | "jl" | "nim" | "sol" | "wgsl" | "glsl" | "hlsl" | "proto" | "graphql" => ("file-code", "t-code"),
        "md" | "mdx" | "txt" | "log" | "rst" | "csv" | "tsv" | "pdf" | "doc" | "docx" | "rtf" => ("file-text", "t-text"),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "avif" | "tif" | "tiff" => ("image", "t-img"),
        // No extension: a folder, but for the files that never have one.
        "" if !name.starts_with('.')
            && !matches!(name.as_str(), "makefile" | "dockerfile" | "license" | "licence" | "readme" | "procfile" | "gemfile" | "rakefile" | "justfile" | "cargo" | "changelog") =>
        {
            ("folder", "t-dir")
        }
        _ => ("file", "t-file"),
    }
}

/// A page with an icon of its own: a pull request, an issue or a commit.
fn web_icon(url: &str) -> Option<(&'static str, &'static str)> {
    let rest = url.split_once("://")?.1;
    let mut parts = rest.split(['/', '?', '#']);
    let host = parts.next()?.to_ascii_lowercase();
    if host != "github.com" && host != "gitlab.com" && !host.ends_with(".github.com") {
        return None;
    }
    let segs: Vec<&str> = parts.filter(|s| !s.is_empty() && *s != "-").collect();
    match segs.get(2).copied() {
        Some("pull" | "pulls" | "merge_requests") if segs.len() >= 4 => Some(("git-pull-request", "t-pr")),
        Some("issues") if segs.len() >= 4 => Some(("circle-dot", "t-issue")),
        Some("commit") if segs.len() >= 4 => Some(("git-commit-horizontal", "t-commit")),
        _ => None,
    }
}

fn svg(name: &str, class: &str) -> String {
    format!("<svg class=\"ln-ic {class}\" width=\"13\" height=\"13\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><use href=\"#lucide-{name}\"/></svg>")
}

fn attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('\'', "&#39;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Text with the pages' addresses in it written bare, those made links. A
/// sentence's last mark (and a ")" it opened before) isn't part of one.
fn autolink(t: &str, out: &mut Vec<Event<'_>>) {
    let mut rest = t;
    loop {
        let at = match (rest.find("https://"), rest.find("http://")) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let Some(i) = at else { break };
        let (before, from) = rest.split_at(i);
        let end = from.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(from.len());
        let mut url = &from[..end];
        while let Some(c) = url.chars().last() {
            let open = c == ')' && url.matches('(').count() < url.matches(')').count();
            if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ']' | '}' | '*' | '\'') || open {
                url = &url[..url.len() - c.len_utf8()];
            } else {
                break;
            }
        }
        if !before.is_empty() {
            out.push(Event::Text(CowStr::from(before.to_string())));
        }
        let scheme = if url.starts_with("https://") { 8 } else { 7 };
        if url.len() <= scheme {
            out.push(Event::Text(CowStr::from(url.to_string())));
            rest = &from[url.len().max(1)..];
            continue;
        }
        out.push(Event::Html(CowStr::from(format!("{}{}</a>", link_open(url, ""), highlight::escape(url)))));
        rest = &from[url.len()..];
    }
    if !rest.is_empty() {
        out.push(Event::Text(CowStr::from(rest.to_string())));
    }
}

fn code_block(info: &str, text: &str) -> String {
    let lang = info.split(|c: char| c == ',' || c.is_whitespace()).next().unwrap_or("").trim();
    let body = if lang.is_empty() { None } else { highlight::highlight_html(text.trim_end_matches('\n'), Some(lang)) };
    let body = body.unwrap_or_else(|| highlight::escape(text.trim_end_matches('\n')));
    let label = if lang.is_empty() { "text".to_string() } else { highlight::escape(lang) };
    format!(
        "<div class=\"code-block\"><div class=\"code-head\"><span class=\"code-lang\">{label}</span><button class=\"code-copy\" type=\"button\" title=\"Copy\"><svg width=\"13\" height=\"13\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><use href=\"#lucide-copy\"/></svg></button></div><pre><code class=\"hl-code\">{body}</code></pre></div>\n"
    )
}

/// An image on this computer (`file:///C:/…/chart.png`, `C:\…\shot.png`,
/// `/home/…/plot.png`), inlined: the window may not load local files.
fn local_image(url: &str) -> Option<String> {
    let u = url.trim();
    let path = if u.starts_with("file://") {
        lary_formats::util::file_url_path(u)
    } else if u.len() > 2 && u.as_bytes()[1] == b':' && u.as_bytes()[0].is_ascii_alphabetic() || u.starts_with('/') && !u.starts_with("//") {
        u.to_string()
    } else {
        return None;
    };
    let mime = lary_formats::util::image_mime(&path)?;
    let part = lary_core::Part::Image { mime: Some(mime), source: lary_core::lsf::MediaSource::Path { path } };
    crate::state::image_src(&part)
}

fn sanitize_url(url: &str) -> String {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:text") || lower.starts_with("vbscript:") {
        "#".into()
    } else {
        url.to_string()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn escapes_html() {
        let h = super::to_html("hi <script>alert(1)</script> [x](javascript:alert(1))");
        assert!(!h.contains("<script>"));
        assert!(!h.contains("javascript:"));
    }

    #[test]
    fn markdown_code_blocks_are_highlighted_and_copyable() {
        let h = super::to_html("text\n\n```rust\nfn main() { let x = 1; }\n```\n\nafter");
        assert!(h.contains("class=\"code-block\""));
        assert!(h.contains("<span class=\"code-lang\">rust</span>"));
        assert!(h.contains("code-copy"));
        assert!(h.contains("hl-"));
        assert!(h.contains("after"));
    }

    #[test]
    fn markdown_code_blocks_escape_unknown_and_raw_html() {
        let h = super::to_html("```\n<script>alert(1)</script>\n```");
        assert!(!h.contains("<script>"));
        assert!(h.contains("&lt;script&gt;"));
        assert!(h.contains("<span class=\"code-lang\">text</span>"));
        let h2 = super::to_html("```\"><img src=x onerror=alert(1)>\nx\n```");
        assert!(!h2.contains("<img"));
    }

    #[test]
    fn links_name_pages_files_and_folders() {
        let h = super::to_html("See [projects.json](app/projects.json:12) and [src/ui](src/ui/).");
        assert!(h.contains("data-path=\"app/projects.json\"") && h.contains("data-line=\"12\"") && h.contains("lucide-braces"), "{h}");
        assert!(h.contains("data-path=\"src/ui/\"") && h.contains("lucide-folder"), "{h}");
        let h = super::to_html("[a.rs](C:\\x\\a.rs#L40-L52) [b](file:///C:/x/b.md)");
        assert!(h.contains("data-line=\"40\"") && h.contains("lucide-file-code") && h.contains("lucide-file-text"), "{h}");
        // Bare addresses: links, the sentence's period and an unopened ")" left out.
        let h = super::to_html("Read https://example.com/a_(b). (or http://x.dev/y)");
        assert!(h.contains("href=\"https://example.com/a_(b)\"") && h.contains("</a>. (or "), "{h}");
        assert!(h.contains("href=\"http://x.dev/y\"") && h.contains("</a>)"), "{h}");
        // Only some pages have an icon.
        let h = super::to_html("[PR](https://github.com/o/r/pull/7) [site](https://example.com)");
        assert!(h.contains("lucide-git-pull-request") && h.matches("<svg").count() == 1, "{h}");
        // Code keeps its words as they are.
        assert!(!super::to_html("`https://example.com`").contains("<a"));
    }

    #[test]
    fn markdown_inline_code_unchanged() {
        let h = super::to_html("use `cargo build` now");
        assert!(h.contains("<code>cargo build</code>"));
        assert!(!h.contains("code-block"));
    }
}
