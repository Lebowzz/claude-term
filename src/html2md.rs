//! A tiny HTML -> markdown converter for the document viewer's HTML preview.
//!
//! Not a browser: it keeps what reads well as text (headings, paragraphs, lists, links, emphasis, code, tables)
//! and drops scripts, styles and layout. Far smaller than a real HTML parser; the viewer offers "open in browser"
//! for the full page.
//!
//! There is no JavaScript engine either. A page whose body is only a placeholder that its scripts fill in
//! (markdown rendered by marked.js and the like) gets its content recovered from where the scripts take it:
//! `<script type="text/markdown">`, `<template>`, `<textarea>`, `<xmp>`, a markdown-tagged `<pre>`/`<div>`,
//! `<noscript>`, or a markdown string in the script itself. When nothing can be recovered, [`page`] says so.

/// Elements whose content is never shown.
/// (`script`, `template`, `textarea`, `noscript` and `xmp` are read separately as possible embedded sources.)
const SKIP: &[&str] = &["title", "style", "svg", "iframe", "object", "canvas"];
/// Elements that start and end a paragraph-like block.
const BLOCKS: &[&str] = &[
    "p", "div", "section", "article", "header", "footer", "main", "nav", "aside", "blockquote", "figure", "figcaption",
    "form", "fieldset", "dl", "dt", "dd", "address", "details", "summary", "body", "html",
];

#[derive(Default)]
struct Out {
    s: String,
    /// Inside a table cell: line breaks become spaces so the row stays on one line.
    cell: usize,
}

impl Out {
    fn ends_blank(&self) -> bool {
        self.s.is_empty() || self.s.ends_with("\n\n")
    }
    fn block(&mut self) {
        if self.cell > 0 {
            self.space();
        } else if !self.ends_blank() {
            self.s.push_str(if self.s.ends_with('\n') { "\n" } else { "\n\n" });
        }
    }
    fn line(&mut self) {
        if self.cell > 0 {
            self.space();
        } else if !self.s.is_empty() && !self.s.ends_with('\n') {
            self.s.push('\n');
        }
    }
    fn space(&mut self) {
        if !self.s.is_empty() && !self.s.ends_with([' ', '\n']) {
            self.s.push(' ');
        }
    }
    fn text(&mut self, t: &str, pre: bool) {
        if pre {
            self.s.push_str(t);
            return;
        }
        for (i, word) in t.split_whitespace().enumerate() {
            if i > 0 || t.starts_with(char::is_whitespace) {
                self.space();
            }
            for c in word.chars() {
                if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '#' | '|') {
                    self.s.push('\\');
                }
                self.s.push(c);
            }
        }
        if t.ends_with(char::is_whitespace) && !t.trim().is_empty() {
            self.space();
        }
    }
}

/// Value of attribute `name` in a tag's source (`a href="x" class=y`).
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find(name).map(|p| p + from) {
        from = pos + name.len();
        let before_ok = pos == 0 || lower.as_bytes()[pos - 1].is_ascii_whitespace();
        let rest = tag[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let v = rest[1..].trim_start();
        return Some(match v.chars().next() {
            Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or("").to_string(),
            _ => v.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").to_string(),
        });
    }
    None
}

/// Decode character references (`&amp;`, `&#169;`, `&#xA9;` and the common named ones).
fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = name.strip_prefix('#') {
                dec.parse().ok().and_then(char::from_u32)
            } else {
                Some(match name {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    "nbsp" => ' ',
                    "copy" => '©',
                    "reg" => '®',
                    "trade" => '™',
                    "mdash" => '—',
                    "ndash" => '–',
                    "hellip" => '…',
                    "laquo" => '«',
                    "raquo" => '»',
                    "lsquo" => '‘',
                    "rsquo" => '’',
                    "ldquo" => '“',
                    "rdquo" => '”',
                    "bull" => '•',
                    "middot" => '·',
                    "times" => '×',
                    "euro" => '€',
                    "deg" => '°',
                    "rarr" => '→',
                    "larr" => '←',
                    _ => return None,
                })
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where a page preview's markdown came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The page's own static content.
    Static,
    /// The page's static text is only a placeholder; this is the content its scripts render, recovered from
    /// markdown or HTML embedded in the page.
    Embedded,
    /// The page builds its content with JavaScript and nothing could be recovered. The markdown is what the
    /// page shows before its scripts run (often just "Loading...").
    Scripted,
}

pub struct Page {
    pub md: String,
    pub source: Source,
    /// For [`Source::Scripted`]: relative markdown files the page's scripts load (`fetch("notes.md")`),
    /// which the viewer can show instead.
    pub fetches: Vec<String>,
    /// The page loads Mermaid, so the browser draws its diagrams.
    pub draws_mermaid: bool,
}

/// Static text with fewer words than this is a placeholder, not content.
const THIN: usize = 40;

/// Preview of a whole page: its static content, or, when that is only a placeholder, what its scripts would show.
pub fn page(html: &str) -> Page {
    let w = walk(html);
    let lower = html.to_ascii_lowercase();
    let draws_mermaid = lower.contains("mermaid") && lower.contains("<script");
    let mut page = Page { md: w.md, source: Source::Static, fetches: Vec::new(), draws_mermaid };
    let have = words(&page.md);
    if have >= THIN {
        return page;
    }
    // Explicit sources first, then a no-script version, then markdown strings handed to a markdown library.
    let noscript: Vec<String> = w.noscript.into_iter().filter(|n| !(n.to_ascii_lowercase().contains("javascript") && words(n) < THIN)).collect();
    let renders_md = ["marked", "markdown", "showdown", "snarkdown", "remarkable", "micromark", "commonmark"].iter().any(|l| lower.contains(l));
    let from_js = || -> Vec<String> {
        if !renders_md {
            return Vec::new();
        }
        w.scripts.iter().filter(|js| js.len() <= 1 << 20).flat_map(|js| js_strings(js)).filter(|s| looks_md(s)).map(|s| dedent(&s)).collect()
    };
    for found in [w.embedded, noscript, from_js()] {
        let md = found.into_iter().filter(|m| words(m) > 0).collect::<Vec<_>>().join("\n\n");
        if words(&md) > have {
            page.md = md;
            page.source = Source::Embedded;
            return page;
        }
    }
    if w.scripted {
        page.source = Source::Scripted;
        page.fetches = w.scripts.iter().flat_map(|js| js_strings(js)).filter(|s| is_md_path(s)).collect();
        page.fetches.dedup();
    }
    page
}

/// A relative path to a markdown file, as a script would fetch it.
fn is_md_path(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    let path = l.split(['?', '#']).next().unwrap_or("");
    (path.ends_with(".md") || path.ends_with(".markdown")) && !l.contains("://") && !l.starts_with("//") && !l.contains(['\n', ' ', '<', '`'])
}

/// Words with at least one letter or digit.
fn words(s: &str) -> usize {
    s.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// HTML rather than markdown (block-level end tags).
fn looks_html(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    ["</p>", "</div>", "</h1>", "</h2>", "</h3>", "</li>", "</section>", "</table>", "</article>"].iter().any(|t| l.contains(t))
}

/// A markdown document: several lines, a heading, and some other markdown structure.
fn looks_md(s: &str) -> bool {
    if looks_html(s) {
        return false;
    }
    let lines: Vec<&str> = s.lines().map(str::trim_start).filter(|l| !l.is_empty()).collect();
    let heading = |l: &&str| {
        let h = l.trim_start_matches('#');
        h.len() < l.len() && l.len() - h.len() <= 6 && h.starts_with(' ')
    };
    let marked = |l: &&str| heading(l) || ["- ", "* ", "> ", "|", "```", "~~~", "1. "].iter().any(|m| l.starts_with(m));
    lines.len() >= 3 && lines.iter().any(heading) && lines.iter().filter(|l| marked(l)).count() >= 2
}

/// Remove the indentation the source's own nesting added (a first line right after the opening quote is not
/// indented, so it doesn't count), and blank lines around it.
fn dedent(s: &str) -> String {
    let s = s.replace("\r\n", "\n");
    let lines: Vec<&str> = s.lines().collect();
    let skip_first = lines.len() > 1 && lines.first().is_some_and(|l| !l.trim().is_empty() && !l.starts_with(char::is_whitespace));
    let indent = lines.iter().skip(usize::from(skip_first)).filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    let out: Vec<&str> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| if i == 0 && skip_first { l } else if l.len() >= indent && l.is_char_boundary(indent) && l[..indent].trim().is_empty() { &l[indent..] } else { l.trim_start() })
        .collect();
    out.join("\n").trim_matches('\n').trim_end().to_string()
}

/// Class names, lowercased.
fn classes(tag: &str) -> Vec<String> {
    attr(tag, "class").map(|c| c.split_whitespace().map(str::to_ascii_lowercase).collect()).unwrap_or_default()
}

/// Code-block language from a `class` (`language-rust`, `lang-js`, `mermaid`).
fn code_lang(tag: &str) -> Option<String> {
    classes(tag).into_iter().find_map(|c| {
        if c == "mermaid" {
            return Some(c);
        }
        c.strip_prefix("language-").or_else(|| c.strip_prefix("lang-")).filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || "+-_#".contains(c))).map(str::to_string)
    })
}

/// An element marked as holding markdown source: id or class such as `markdown`, `md`, `content-md`, `md-source`.
fn md_tagged(tag: &str) -> bool {
    let names = classes(tag).into_iter().chain(attr(tag, "id").map(|i| i.to_ascii_lowercase()));
    names.into_iter().any(|n| n.split(['-', '_']).any(|p| p == "md" || p == "markdown") && n != "markdown-body")
}

/// End of the element whose start tag ends at `from`: (start of its end tag, index just past it). `lower` is the
/// lowercased source. Raw-text elements (script, textarea) end at the first end tag; others count nesting.
fn element_end(lower: &str, from: usize, name: &str, nested: bool) -> (usize, usize) {
    let (open, close) = (format!("<{name}"), format!("</{name}"));
    let bounded = |at: usize, len: usize| lower.as_bytes().get(at + len).is_none_or(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
    let mut depth = 0usize;
    let mut pos = from;
    loop {
        let Some(c) = lower[pos..].find(&close).map(|p| p + pos) else { return (lower.len(), lower.len()) };
        if nested {
            let mut p = pos;
            while let Some(o) = lower[p..c].find(&open).map(|o| o + p) {
                if bounded(o, open.len()) {
                    depth += 1;
                }
                p = o + open.len();
            }
        }
        let after = lower[c..].find('>').map_or(lower.len(), |e| c + e + 1);
        if !bounded(c, close.len()) {
            pos = after;
            continue;
        }
        if depth == 0 {
            return (c, after);
        }
        depth -= 1;
        pos = after;
    }
}

/// Drop tags, keep text.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('<') {
        out.push_str(&rest[..p]);
        rest = rest[p..].find('>').map_or("", |e| &rest[p + e + 1..]);
    }
    out.push_str(rest);
    out
}

/// Embedded content as markdown: HTML is converted, markdown kept.
fn as_markdown(s: &str) -> String {
    if looks_html(s) { convert(s) } else { dedent(s) }
}

/// The string literals of a script, unescaped: quoted strings and template literals (`${...}` kept as written),
/// with `"a" + "b"` joined. Comments are skipped; regular expressions are not understood, but a quoted string
/// ends at a line break, so a stray quote spoils at most one line.
fn js_strings(js: &str) -> Vec<String> {
    let b = js.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut join = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i = js[i..].find('\n').map_or(b.len(), |e| i + e),
            b'/' if b.get(i + 1) == Some(&b'*') => i = js[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2),
            q @ (b'"' | b'\'' | b'`') => {
                let (s, end) = js_string(js, i + 1, q);
                match out.last_mut() {
                    Some(last) if join => last.push_str(&s),
                    _ => out.push(s),
                }
                i = end;
                // `+` followed by another string: one string.
                let next = js[i..].trim_start();
                join = next.strip_prefix('+').is_some_and(|n| n.trim_start().starts_with(['"', '\'', '`']));
                if join {
                    i = js.len() - next.len() + 1;
                }
            }
            c => {
                join &= c.is_ascii_whitespace();
                i += 1;
            }
        }
    }
    out
}

/// One string literal starting after its opening quote `q` at `from`: (value, index past the closing quote).
fn js_string(js: &str, from: usize, q: u8) -> (String, usize) {
    let mut s = String::new();
    let mut chars = js[from..].char_indices().peekable();
    while let Some((p, c)) = chars.next() {
        match c {
            _ if c as u32 == q as u32 => return (s, from + p + 1),
            '\n' if q != b'`' => return (s, from + p),
            '$' if q == b'`' && chars.peek().is_some_and(|&(_, n)| n == '{') => {
                // Keep `${expr}` as written, through its matching brace.
                let mut depth = 0;
                s.push('$');
                for (_, c) in chars.by_ref() {
                    s.push(c);
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            '\\' => match chars.next() {
                Some((_, 'n')) => s.push('\n'),
                Some((_, 't')) => s.push('\t'),
                Some((_, 'r' | '\n')) => {}
                Some((p, 'u')) => {
                    let rest = &js[from + p + 1..];
                    let (hex, len) = match rest.strip_prefix('{') {
                        Some(r) => (r.split('}').next().unwrap_or(""), r.find('}').map_or(0, |e| e + 2)),
                        None => (rest.get(..4).unwrap_or(""), 4),
                    };
                    match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                        Some(c) => {
                            s.push(c);
                            for _ in 0..len {
                                chars.next();
                            }
                        }
                        None => s.push('u'),
                    }
                }
                Some((p, 'x')) => match js.get(from + p + 1..from + p + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        s.push(v as char);
                        chars.next();
                        chars.next();
                    }
                    None => s.push('x'),
                },
                Some((_, c)) => s.push(c),
                None => {}
            },
            c => s.push(c),
        }
    }
    (s, js.len())
}

/// What one pass over the page finds.
struct Walk {
    /// The static content as markdown.
    md: String,
    /// Markdown recovered from places scripts read it from (in document order).
    embedded: Vec<String>,
    /// `<noscript>` content, as markdown.
    noscript: Vec<String>,
    /// Inline JavaScript.
    scripts: Vec<String>,
    /// The page runs scripts (inline or loaded).
    scripted: bool,
}

/// Static content of an HTML fragment as markdown.
pub fn convert(html: &str) -> String {
    walk(html).md
}

fn walk(html: &str) -> Walk {
    let lower = html.to_ascii_lowercase();
    let mut w = Walk { md: String::new(), embedded: Vec::new(), noscript: Vec::new(), scripts: Vec::new(), scripted: false };
    let mut out = Out::default();
    let mut skip: Option<String> = None;
    let mut pre = 0usize;
    // Open <a> elements: whether each one printed a "[" (it had a usable href).
    let mut links: Vec<Option<String>> = Vec::new();
    // Open lists: None = bullets, Some(n) = next number.
    let mut lists: Vec<Option<u32>> = Vec::new();
    let (mut rows, mut cells) = (0usize, 0usize);
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if !rest.starts_with('<') {
            let next = rest.find('<').unwrap_or(rest.len());
            if skip.is_none() {
                out.text(&decode(&rest[..next]), pre > 0);
            }
            i += next;
            continue;
        }
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        let Some(end) = rest.find('>') else { break };
        let src = &rest[1..end];
        i += end + 1;
        let closing = src.starts_with('/');
        let name = src.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
        if let Some(s) = &skip {
            if closing && name == *s {
                skip = None;
            }
            continue;
        }
        if !closing && SKIP.contains(&name.as_str()) && !src.ends_with('/') {
            skip = Some(name);
            continue;
        }
        // Elements read whole: possible sources of the content scripts would render, and Mermaid diagrams.
        if !closing && !src.ends_with('/') {
            let raw = matches!(name.as_str(), "script" | "textarea" | "xmp");
            let read = match name.as_str() {
                "script" | "textarea" | "xmp" | "template" | "noscript" => true,
                "div" => md_tagged(src) || code_lang(src).as_deref() == Some("mermaid"),
                "pre" => md_tagged(src),
                _ => false,
            };
            if read {
                let (inner_end, after) = element_end(&lower, i, &name, !raw);
                let inner = &html[i..inner_end];
                let mut took = true;
                match name.as_str() {
                    "script" => {
                        let ty = attr(src, "type").unwrap_or_default().to_ascii_lowercase();
                        let ty = ty.trim();
                        if ty.contains("markdown") || ty == "text/md" {
                            w.embedded.push(dedent(inner));
                        } else if ty.is_empty() || ty == "module" || ["javascript", "ecmascript", "babel", "jsx", "typescript"].iter().any(|t| ty.contains(t)) {
                            w.scripted = true;
                            w.scripts.push(inner.to_string());
                        } else if !ty.contains("json") && (looks_html(inner) || looks_md(inner)) {
                            w.embedded.push(as_markdown(inner));
                        }
                    }
                    "textarea" | "xmp" => w.embedded.push(dedent(&decode(inner))),
                    "template" => w.embedded.push(if looks_html(inner) { convert(inner) } else { dedent(&decode(inner)) }),
                    "noscript" => w.noscript.push(convert(inner)),
                    _ if md_tagged(src) && !looks_html(inner) => w.embedded.push(dedent(&decode(&strip_tags(inner)))),
                    _ if code_lang(src).as_deref() == Some("mermaid") => {
                        let code = dedent(&decode(&strip_tags(inner)));
                        out.block();
                        out.s.push_str(&format!("```mermaid\n{code}\n```"));
                        out.block();
                    }
                    // A markdown-tagged element that holds HTML (rendered output): read it normally.
                    _ => took = false,
                }
                if took {
                    i = after;
                    continue;
                }
            }
        }
        match (name.as_str(), closing) {
            (h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6"), false) => {
                out.block();
                out.s.push_str(&"#".repeat(h[1..].parse().unwrap_or(1)));
                out.s.push(' ');
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => out.block(),
            (b, _) if BLOCKS.contains(&b) => out.block(),
            ("br", _) => {
                if pre > 0 {
                    out.s.push('\n');
                } else if out.cell > 0 {
                    out.space();
                } else {
                    out.s.push_str("  \n");
                }
            }
            ("hr", _) => {
                out.block();
                out.s.push_str("---");
                out.block();
            }
            ("ul", false) => {
                out.line();
                lists.push(None);
            }
            ("ol", false) => {
                out.line();
                lists.push(Some(attr(src, "start").and_then(|v| v.parse().ok()).unwrap_or(1)));
            }
            ("ul" | "ol", true) => {
                lists.pop();
                if lists.is_empty() {
                    out.block();
                }
            }
            ("li", false) => {
                out.line();
                out.s.push_str(&"   ".repeat(lists.len().saturating_sub(1)));
                match lists.last_mut() {
                    Some(Some(n)) => {
                        out.s.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => out.s.push_str("- "),
                }
            }
            ("li", true) => out.line(),
            ("a", false) => {
                let href = attr(src, "href").filter(|h| !h.is_empty() && !h.starts_with("javascript:"));
                if href.is_some() {
                    out.s.push('[');
                }
                links.push(href);
            }
            ("a", true) => {
                if let Some(Some(href)) = links.pop() {
                    out.s.push_str(&format!("]({})", href.replace(' ', "%20").replace(')', "%29")));
                }
            }
            ("strong" | "b", _) if pre == 0 => out.s.push_str("**"),
            ("em" | "i", _) if pre == 0 => out.s.push('*'),
            ("del" | "s", _) if pre == 0 => out.s.push_str("~~"),
            ("code" | "kbd" | "samp", _) if pre == 0 => out.s.push('`'),
            ("pre", false) => {
                out.block();
                // The language from the <pre>'s class or its <code>'s.
                let next = html[i..].trim_start();
                let code_tag = next.strip_prefix("<code").filter(|r| r.starts_with([' ', '>', '\n', '\t'])).map(|r| r.split('>').next().unwrap_or(""));
                let lang = code_lang(src).or_else(|| code_tag.and_then(code_lang)).unwrap_or_default();
                out.s.push_str(&format!("```{lang}\n"));
                pre += 1;
                // Like a browser: the line break right after <pre> isn't content.
                i += html[i..].strip_prefix("\r\n").or_else(|| html[i..].strip_prefix('\n')).map_or(0, |r| html.len() - i - r.len());
            }
            ("pre", true) => {
                pre = pre.saturating_sub(1);
                out.line();
                out.s.push_str("```");
                out.block();
            }
            ("img", _) => {
                if let Some(alt) = attr(src, "alt").filter(|a| !a.trim().is_empty()) {
                    out.text(&format!("[image: {}]", decode(&alt)), false);
                }
            }
            ("table", false) => {
                out.block();
                rows = 0;
            }
            ("table", true) => out.block(),
            ("tr", false) => {
                out.line();
                out.s.push('|');
                cells = 0;
            }
            ("tr", true) => {
                rows += 1;
                if rows == 1 {
                    out.s.push_str("\n|");
                    out.s.push_str(&" --- |".repeat(cells.max(1)));
                }
                out.s.push('\n');
            }
            ("td" | "th", false) => {
                out.cell += 1;
                out.s.push(' ');
            }
            ("td" | "th", true) => {
                out.cell = out.cell.saturating_sub(1);
                out.s.truncate(out.s.trim_end_matches(' ').len());
                out.s.push_str(" |");
                cells += 1;
            }
            _ => {}
        }
    }
    // Tidy: no runs of blank lines.
    let mut s = out.s;
    while s.contains("\n\n\n") {
        s = s.replace("\n\n\n", "\n\n");
    }
    w.md = s.trim().to_string();
    w
}

#[cfg(test)]
mod tests {
    use super::{Source, convert, page};

    #[test]
    fn keeps_content_drops_code() {
        let md = convert("<html><head><title>T</title><style>body{color:red}</style></head><body><script>var x=1;</script><h1>Title</h1><p>Some <b>bold</b> &amp; <a href=\"page two.html\">a link</a>.</p></body></html>");
        assert_eq!(md, "# Title\n\nSome **bold** & [a link](page%20two.html).");
    }

    #[test]
    fn lists_and_code() {
        let md = convert("<ul><li>one</li><li>two<ol><li>a</li><li>b</li></ol></li></ul><pre><code>x  = 1;\n</code></pre>");
        assert_eq!(md, "- one\n- two\n   1. a\n   2. b\n\n```\nx  = 1;\n```");
    }

    #[test]
    fn tables_get_a_header_row() {
        let md = convert("<table><tr><th>A</th><th>B</th></tr><tr><td><p>1</p></td><td>2</td></tr></table>");
        assert_eq!(md, "| A | B |\n| --- | --- |\n| 1 | 2 |");
    }

    #[test]
    fn escapes_markdown_and_decodes_entities() {
        assert_eq!(convert("<p>a_b *c* &lt;tag&gt; &#169; &#x2192; &bogus;</p>"), "a\\_b \\*c\\* \\<tag> © → &bogus;");
    }

    /// A page of `n` words of plain prose.
    fn prose(n: usize) -> String {
        (0..n).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn markdown_in_a_js_string_rendered_by_marked() {
        // Shaped like a generated notes page: placeholder, marked from a CDN, markdown as one escaped string.
        let html = r##"<!DOCTYPE html><html><head><meta charset="utf-8"><title>Plan</title><style>.mermaid{border:1px}</style></head>
<body><main id="doc">Loading…</main>
<script src="https://cdn.example/marked.min.js"></script>
<script type="module">
 import mermaid from "https://cdn.example/mermaid.esm.min.mjs";
 // Don't touch: it's generated.
 const md = "# Plan \u2014 draft\n\nWhy we \"merge\" the two services.\n\n## Shape\n\n```mermaid\ngraph TD\n  A[Client] --> B[API]\n```\n\n- one\n- two\n";
 const doc = document.getElementById("doc");
 doc.innerHTML = marked.parse(md);
 doc.querySelectorAll("pre > code.language-mermaid").forEach(c => { const d = document.createElement('div'); d.className = 'mermaid'; });
 await mermaid.run({ querySelector: ".mermaid" });
</script></body></html>"##;
        let p = page(html);
        assert_eq!(p.source, Source::Embedded);
        assert!(p.draws_mermaid);
        assert_eq!(p.md, "# Plan — draft\n\nWhy we \"merge\" the two services.\n\n## Shape\n\n```mermaid\ngraph TD\n  A[Client] --> B[API]\n```\n\n- one\n- two");
    }

    #[test]
    fn indented_template_literal_and_joined_strings() {
        let html = "<div id=app>Loading...</div><script>\n  const intro = `\n    # Title\n\n    Hello ${user.name}, see \\`code\\`.\n\n    - a\n    - b\n  `;\n  const more = '## Next\\n\\n' +\n    '- c\\n' + '- d\\n' + 'end';\n  app.innerHTML = markdownit().render(intro + more);\n</script>";
        let p = page(html);
        assert_eq!(p.source, Source::Embedded);
        assert_eq!(p.md, "# Title\n\nHello ${user.name}, see `code`.\n\n- a\n- b\n\n## Next\n\n- c\n- d\nend");
    }

    #[test]
    fn markdown_script_template_textarea_xmp_and_tagged_pre() {
        let md_script = page("<body><div id=out></div><script type=\"text/markdown\" id=src>\n    # From script\n\n    Some *text*.\n</script><script>out.innerHTML = marked.parse(src.textContent)</script></body>");
        assert_eq!((md_script.source, md_script.md.as_str()), (Source::Embedded, "# From script\n\nSome *text*."));

        let template = page("<p>Loading</p><template id=t><h2>Section</h2><p>Body text here.</p></template><script>document.body.append(t.content)</script>");
        assert_eq!((template.source, template.md.as_str()), (Source::Embedded, "## Section\n\nBody text here."));

        let textarea = page("<textarea id=md style=display:none>\n# Notes\n\n1 &lt; 2 &amp; that's fine\n</textarea><div id=view></div><script src=showdown.js></script>");
        assert_eq!((textarea.source, textarea.md.as_str()), (Source::Embedded, "# Notes\n\n1 < 2 & that's fine"));

        let xmp = page("<xmp theme=united>\n# Strapdown\n\n- x\n</xmp><script src=strapdown.js></script>");
        assert_eq!((xmp.source, xmp.md.as_str()), (Source::Embedded, "# Strapdown\n\n- x"));

        let pre = page("<pre id=\"markdown-source\" hidden># Hidden source\n\nA -&gt; B</pre><article id=out></article><script>out.innerHTML = marked.parse(document.getElementById('markdown-source').textContent)</script>");
        assert_eq!((pre.source, pre.md.as_str()), (Source::Embedded, "# Hidden source\n\nA -> B"));
    }

    #[test]
    fn noscript_version_is_used_but_not_an_enable_javascript_notice() {
        let with = page("<div id=root></div><noscript><h1>Report</h1><p>The full report, readable without scripts.</p></noscript><script src=app.js></script>");
        assert_eq!((with.source, with.md.as_str()), (Source::Embedded, "# Report\n\nThe full report, readable without scripts."));

        let notice = page("<noscript>You need to enable JavaScript to run this app.</noscript><div id=root></div><script src=/static/js/main.js></script>");
        assert_eq!((notice.source, notice.md.as_str()), (Source::Scripted, ""));
    }

    #[test]
    fn js_built_page_is_reported_not_shown_as_a_placeholder() {
        let p = page("<html><body><h1>Dashboard</h1><div id=app>Loading...</div><script>\n// it's built from data\nconst rows = [{name: 'a', value: 1}];\nfor (const r of rows) { const li = document.createElement('li'); li.textContent = r.name; app.appendChild(li); }\n</script></body></html>");
        assert_eq!(p.source, Source::Scripted);
        assert_eq!(p.md, "# Dashboard\n\nLoading...");
        assert!(p.fetches.is_empty());
        assert!(!p.draws_mermaid);
    }

    #[test]
    fn fetched_markdown_file_is_offered() {
        let p = page("<main id=doc>Loading…</main><script src=marked.js></script><script>fetch('notes/plan.md?v=2').then(r => r.text()).then(t => doc.innerHTML = marked.parse(t)); fetch('https://x.example/a.md');</script>");
        assert_eq!(p.source, Source::Scripted);
        assert_eq!(p.fetches, vec!["notes/plan.md?v=2".to_string()]);
    }

    #[test]
    fn substantial_static_content_wins_over_embedded_sources() {
        let html = format!("<h1>Static</h1><p>{}</p><script type=text/markdown># Other\n\n- x\n- y</script><script>const s = `# Hidden\n\n- a\n- b`; marked.parse(s)</script>", prose(60));
        let p = page(&html);
        assert_eq!(p.source, Source::Static);
        assert!(p.md.starts_with("# Static\n\nword0 word1"));
        assert!(!p.md.contains("Other") && !p.md.contains("Hidden"));
        // A short page without scripts is just short.
        let short = page("<p>Hi.</p>");
        assert_eq!((short.source, short.md.as_str()), (Source::Static, "Hi."));
    }

    #[test]
    fn script_markdown_lookalikes_without_a_markdown_library_are_ignored() {
        let p = page("<div id=app>Loading</div><script>const help = `# Usage\n\n- run it\n- stop it`; app.textContent = help;</script>");
        assert_eq!(p.source, Source::Scripted);
    }

    #[test]
    fn mermaid_and_code_languages_become_fenced_blocks() {
        let md = convert("<h2>Flow</h2><div class=\"mermaid\">\n  graph TD\n    A --&gt; B<br>\n</div><pre class=\"mermaid\">\nsequenceDiagram\n  A-&gt;&gt;B: hi\n</pre><pre><code class=\"language-rust\">fn main() {}</code></pre>");
        assert_eq!(md, "## Flow\n\n```mermaid\ngraph TD\n  A --> B\n```\n\n```mermaid\nsequenceDiagram\n  A->>B: hi\n```\n\n```rust\nfn main() {}\n```");
    }

    #[test]
    fn rendered_markdown_body_and_head_scripts_read_normally() {
        // GitHub's class for rendered markdown holds HTML: read as the page's content, not as a source.
        assert_eq!(convert("<div class=\"markdown-body\"><h1>Doc</h1><p>Text</p></div>"), "# Doc\n\nText");
        // A markdown source in <head> is still found; the head's title is not shown.
        let p = page("<html><head><title>T</title><script type=text/x-markdown># In head\n\nbody</script></head><body><div id=c></div><script src=m.js></script></body></html>");
        assert_eq!((p.source, p.md.as_str()), (Source::Embedded, "# In head\n\nbody"));
    }
}
