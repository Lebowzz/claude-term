//! Links in terminal text: plain `http(s)://` URLs found under the pointer, and what an OSC 8 hyperlink
//! target (or a found URL) should open as. Pure functions; the lookup in the grid lives in `view`.

use std::ops::Range;
use std::path::{Path, PathBuf};

/// Characters that can be part of a plain URL in terminal text. Whitespace and the usual delimiters end it.
fn url_char(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !matches!(c, '\0' | '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^')
}

fn starts_with_ci(text: &[char], at: usize, prefix: &str) -> bool {
    let n = prefix.chars().count();
    at + n <= text.len() && text[at..at + n].iter().zip(prefix.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

/// The `http://` / `https://` URL covering index `at` of `text` (one char per terminal cell), if any.
/// Trailing sentence punctuation and unbalanced closing brackets are not part of it, so
/// "(see https://x.org/a)." gives "https://x.org/a".
pub fn url_at(text: &[char], at: usize) -> Option<Range<usize>> {
    if at >= text.len() || !url_char(text[at]) {
        return None;
    }
    let mut s = at;
    while s > 0 && url_char(text[s - 1]) {
        s -= 1;
    }
    let mut e = at + 1;
    while e < text.len() && url_char(text[e]) {
        e += 1;
    }
    // The last scheme that starts at or before the pointer ("x=https://a" starts at "https").
    let (start, scheme) = (s..=at).rev().find_map(|i| {
        ["https://", "http://"].into_iter().find(|p| starts_with_ci(text, i, p)).map(|p| (i, p.len()))
    })?;
    let mut end = e;
    loop {
        let Some(&last) = text[..end].last() else { break };
        let unbalanced = |open: char, close: char| {
            last == close && text[start..end].iter().filter(|&&c| c == close).count() > text[start..end].iter().filter(|&&c| c == open).count()
        };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*') || unbalanced('(', ')') || unbalanced('[', ']') {
            end -= 1;
        } else {
            break;
        }
    }
    (end > start + scheme && at < end).then_some(start..end)
}

/// What a link should open as.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// http(s) or mailto: the default browser / mail app.
    Web(String),
    /// A local file (from `file://` or a plain path, relative ones resolved against the pane's folder).
    File(PathBuf),
    /// Any other scheme: not opened (a program could otherwise launch arbitrary protocol handlers).
    Refused,
}

/// Decide what to do with a hyperlink target. `cwd` is the pane's working folder, if known.
pub fn classify(link: &str, cwd: Option<&str>) -> Target {
    let link = link.trim();
    let lower = link.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        return Target::Web(link.to_string());
    }
    if lower.starts_with("file:") {
        return file_url_to_path(link).map_or(Target::Refused, |p| Target::File(resolve(p, cwd)));
    }
    let path = strip_line_suffix(link);
    if has_scheme(path) || path.is_empty() {
        return Target::Refused;
    }
    let path = if cfg!(windows) { path.replace('/', "\\") } else { path.to_string() };
    Target::File(resolve(PathBuf::from(path), cwd))
}

/// A URL scheme ("x:" with at least two letters, so "C:\..." is a drive, not a scheme).
fn has_scheme(s: &str) -> bool {
    match s.find(':') {
        Some(i) if i >= 2 => s[..i].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) && s.as_bytes()[0].is_ascii_alphabetic(),
        _ => false,
    }
}

/// "src/main.rs:12" or "src/main.rs:12:5" → "src/main.rs" (a colon can't be in a Windows file name).
fn strip_line_suffix(s: &str) -> &str {
    let mut s = s;
    for _ in 0..2 {
        match s.rfind(':') {
            Some(i) if i + 1 < s.len() && i > 1 && s[i + 1..].bytes().all(|b| b.is_ascii_digit()) => s = &s[..i],
            _ => break,
        }
    }
    s
}

fn resolve(p: PathBuf, cwd: Option<&str>) -> PathBuf {
    match cwd {
        Some(c) if p.is_relative() && !p.has_root() => Path::new(c).join(p),
        _ => p,
    }
}

/// `file:///C:/a%20b/c.md#x` → `C:\a b\c.md`; `file://server/share/x` → `\\server\share\x`.
pub fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url.get(..5).filter(|s| s.eq_ignore_ascii_case("file:")).map(|_| &url[5..])?;
    let rest = rest.split(['#', '?']).next().unwrap_or("");
    let path = match rest.strip_prefix("//") {
        Some(r) => {
            let (host, p) = r.split_at(r.find('/').unwrap_or(r.len()));
            if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
                p.to_string()
            } else {
                format!("//{host}{p}")
            }
        }
        None => rest.to_string(),
    };
    let mut path = percent_decode(&path);
    // "/C:/x" (or the old "/C|/x") is a drive path.
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b[2] == b':' || b[2] == b'|') {
        path = format!("{}:{}", &path[1..2], &path[3..]);
    }
    if path.is_empty() {
        return None;
    }
    if cfg!(windows) {
        path = path.replace('/', "\\");
    }
    Some(PathBuf::from(path))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(line: &str, at_char: &str) -> Option<String> {
        let chars: Vec<char> = line.chars().collect();
        let at = line.find(at_char).map(|b| line[..b].chars().count())?;
        url_at(&chars, at).map(|r| chars[r].iter().collect())
    }

    #[test]
    fn finds_the_url_under_the_pointer() {
        assert_eq!(find("see https://example.com/a?b=1 now", "example").as_deref(), Some("https://example.com/a?b=1"));
        // Pointer on the scheme itself, and on the last character.
        assert_eq!(find("http://x.org/y", "http").as_deref(), Some("http://x.org/y"));
        assert_eq!(find("go to http://x.org/y", "/y").as_deref(), Some("http://x.org/y"));
        // Not on a URL.
        assert_eq!(find("see https://example.com now", "see"), None);
        assert_eq!(find("see https://example.com now", "now"), None);
        assert_eq!(find("no scheme example.com here", "example"), None);
        assert_eq!(find("https:// alone", "https"), None);
    }

    #[test]
    fn surrounding_punctuation_is_not_part_of_the_url() {
        assert_eq!(find("(see https://x.org/a).", "x.org").as_deref(), Some("https://x.org/a"));
        assert_eq!(find("Docs: https://x.org/b.", "x.org").as_deref(), Some("https://x.org/b"));
        assert_eq!(find("'https://x.org/c', and", "x.org").as_deref(), Some("https://x.org/c"));
        assert_eq!(find("<https://x.org/d>", "x.org").as_deref(), Some("https://x.org/d"));
        assert_eq!(find("\"https://x.org/e\"", "x.org").as_deref(), Some("https://x.org/e"));
        assert_eq!(find("[link](https://x.org/f)", "x.org").as_deref(), Some("https://x.org/f"));
        // Balanced brackets inside the URL stay.
        assert_eq!(find("https://en.wikipedia.org/wiki/Rust_(language) ok", "wiki/").as_deref(), Some("https://en.wikipedia.org/wiki/Rust_(language)"));
        assert_eq!(find("url=https://x.org/g;", "x.org").as_deref(), Some("https://x.org/g"));
        // The pointer on trailing punctuation is not on the link.
        assert_eq!(find("at https://x.org/h. Next", ". Next"), None);
    }

    #[test]
    fn file_urls_become_paths() {
        if cfg!(windows) {
            assert_eq!(file_url_to_path("file:///C:/Users/me/My%20Doc.md"), Some(PathBuf::from(r"C:\Users\me\My Doc.md")));
            assert_eq!(file_url_to_path("FILE://localhost/C:/x/y.rs#L10"), Some(PathBuf::from(r"C:\x\y.rs")));
            assert_eq!(file_url_to_path("file:///C|/old/style.txt"), Some(PathBuf::from(r"C:\old\style.txt")));
            assert_eq!(file_url_to_path("file://server/share/a.txt"), Some(PathBuf::from(r"\\server\share\a.txt")));
            assert_eq!(file_url_to_path("file:///d:/a%2Bb.md?x=1"), Some(PathBuf::from(r"d:\a+b.md")));
        }
        assert_eq!(file_url_to_path("file://"), None);
        assert_eq!(file_url_to_path("https://x"), None);
    }

    #[test]
    fn links_dispatch_by_kind() {
        assert_eq!(classify("https://example.com", None), Target::Web("https://example.com".into()));
        assert_eq!(classify("HTTP://example.com", None), Target::Web("HTTP://example.com".into()));
        assert_eq!(classify("mailto:a@b.c", None), Target::Web("mailto:a@b.c".into()));
        // Arbitrary protocol handlers are never launched.
        assert_eq!(classify("ms-settings:privacy", None), Target::Refused);
        assert_eq!(classify("javascript:alert(1)", None), Target::Refused);
        assert_eq!(classify("", None), Target::Refused);
        if cfg!(windows) {
            assert_eq!(classify("file:///C:/a/b.md", Some(r"D:\w")), Target::File(PathBuf::from(r"C:\a\b.md")));
            assert_eq!(classify(r"C:\a\b.rs:12:4", None), Target::File(PathBuf::from(r"C:\a\b.rs")));
            assert_eq!(classify("C:/a/notes.md", Some(r"D:\w")), Target::File(PathBuf::from(r"C:\a\notes.md")));
            // Relative paths resolve against the pane's folder.
            assert_eq!(classify(r"docs\x.md", Some(r"D:\w")), Target::File(PathBuf::from(r"D:\w\docs\x.md")));
            assert_eq!(classify("src/main.rs:40", Some(r"D:\w")), Target::File(PathBuf::from(r"D:\w\src\main.rs")));
        }
        assert_eq!(classify("README.md", None), Target::File(PathBuf::from("README.md")));
        assert_eq!(classify("main.rs:7", None), Target::File(PathBuf::from("main.rs")));
    }
}
