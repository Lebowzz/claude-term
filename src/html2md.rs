//! A tiny HTML -> markdown converter for the document viewer's HTML preview.
//!
//! Not a browser: it keeps what reads well as text (headings, paragraphs, lists, links, emphasis, code, tables)
//! and drops scripts, styles and layout. Far smaller than a real HTML parser; the viewer offers "open in browser"
//! for the full page.

/// Elements whose content is never shown.
const SKIP: &[&str] = &["head", "title", "script", "style", "noscript", "template", "svg", "iframe", "object", "canvas"];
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

pub fn convert(html: &str) -> String {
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
                out.s.push_str("```\n");
                pre += 1;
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
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::convert;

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
}
