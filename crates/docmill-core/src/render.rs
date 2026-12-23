//! Turns a [`Document`] into Markdown, plain text or HTML.

use crate::model::*;
use std::fmt::Write;

pub fn markdown(doc: &Document) -> String {
    let mut out = String::new();
    let mut prev: Option<&BlockKind> = None;
    for block in &doc.blocks {
        let tight = matches!((prev, &block.kind), (Some(BlockKind::ListItem { .. }), BlockKind::ListItem { .. }));
        if prev.is_some() {
            out.push_str(if tight { "\n" } else { "\n\n" });
        }
        out.push_str(&block_markdown(&block.kind));
        prev = Some(&block.kind);
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub(crate) fn block_markdown(kind: &BlockKind) -> String {
    match kind {
        BlockKind::Heading { level, spans } => {
            // Headings are already emphasised, so bold markers inside them are only noise.
            let spans: Vec<Span> = spans.iter().map(|s| Span { bold: false, ..s.clone() }).collect();
            let text = inline(&normalize(spans), false).replace('\n', " ");
            format!("{} {}", "#".repeat((*level).clamp(1, 6) as usize), text)
        }
        BlockKind::Paragraph { spans } => escape_line_starts(&inline(spans, false)).replace('\n', "  \n"),
        BlockKind::ListItem { level, number, spans } => {
            let marker = match number {
                Some(n) => format!("{n}. "),
                None => "- ".to_string(),
            };
            let indent = "    ".repeat(*level as usize);
            let body = inline(spans, false).replace('\n', &format!("  \n{indent}{}", " ".repeat(marker.len())));
            format!("{indent}{marker}{body}")
        }
        BlockKind::Quote { spans } => {
            format!("> {}", inline(spans, false).replace('\n', "  \n> "))
        }
        BlockKind::Code { language, text } => {
            let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
            let fence = "`".repeat(longest.max(2) + 1);
            format!("{fence}{}\n{}\n{fence}", language.as_deref().unwrap_or(""), text.trim_end())
        }
        BlockKind::Table { header, rows } => table_markdown(*header, rows),
        BlockKind::Image { alt } => format!("*[Image: {}]*", alt.replace('\n', " ")),
    }
}

fn table_markdown(header: bool, rows: &[Vec<Cell>]) -> String {
    let grid = table_grid(rows);
    let width = grid.first().map_or(0, Vec::len);
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let line = |out: &mut String, cells: &[Option<&Cell>], plain: bool| {
        out.push('|');
        for cell in cells {
            let text = cell.map_or(String::new(), |c| {
                // Headers stand out already, so bold markers would only add noise.
                let unbold = || normalize(c.spans.iter().map(|s| Span { bold: false, ..s.clone() }).collect());
                inline(&if plain { unbold() } else { c.spans.clone() }, true).replace('\n', "<br>")
            });
            let _ = write!(out, " {text} |");
        }
    };
    let body = if header {
        line(&mut out, &grid[0], true);
        &grid[1..]
    } else {
        line(&mut out, &vec![None; width], true);
        &grid[..]
    };
    out.push('\n');
    out.push('|');
    out.push_str(&" --- |".repeat(width));
    for row in body {
        out.push('\n');
        line(&mut out, row, false);
    }
    out
}

fn inline(spans: &[Span], in_table: bool) -> String {
    let mut out = String::new();
    for span in spans {
        // Emphasis markers must touch the text, so spaces go outside them.
        let core = span.text.trim_matches(|c: char| c.is_whitespace());
        if core.is_empty() {
            out.push_str(&span.text);
            continue;
        }
        let start = span.text.find(core).unwrap_or(0);
        out.push_str(&span.text[..start]);
        let mut text = if span.code {
            let fence = if core.contains('`') { "``" } else { "`" };
            let pad = if core.starts_with('`') || core.ends_with('`') { " " } else { "" };
            format!("{fence}{pad}{core}{pad}{fence}")
        } else {
            escape(core)
        };
        if in_table {
            text = text.replace('|', "\\|");
        }
        let mark = match (span.bold, span.italic) {
            (true, true) => "***",
            (true, false) => "**",
            (false, true) => "*",
            (false, false) => "",
        };
        text = format!("{mark}{text}{mark}");
        if let Some(url) = &span.link {
            let url = url.replace(' ', "%20").replace('(', "%28").replace(')', "%29").replace(['\n', '\r'], "");
            text = format!("[{text}]({url})");
        }
        out.push_str(&text);
        out.push_str(&span.text[start + core.len()..]);
    }
    out
}

/// Escapes only what Markdown would really misread, so the output stays easy to read.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut prev = ' ';
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied().unwrap_or(' ');
        let needs = match c {
            '*' => !(prev.is_whitespace() && next.is_whitespace()),
            '_' => !(prev.is_alphanumeric() && next.is_alphanumeric()),
            '`' => true,
            '\\' => next.is_ascii_punctuation(),
            '<' => next.is_ascii_alphabetic() || next == '/' || next == '!',
            ']' => next == '(',
            _ => false,
        };
        if needs {
            out.push('\\');
        }
        out.push(c);
        prev = c;
    }
    out
}

/// Stops a paragraph that happens to start with `#`, `-`, `1.` or `>` from changing meaning.
fn escape_line_starts(text: &str) -> String {
    let fix = |line: &str| -> String {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &line[digits..];
        if digits > 0 && digits < 10 && (rest.starts_with(". ") || rest.starts_with(") ")) {
            return format!("{}\\{}", &line[..digits], rest);
        }
        let hashes = line.bytes().take_while(|b| *b == b'#').count();
        let marker = ["- ", "+ ", "* ", ">"].iter().any(|m| line.starts_with(m));
        let rule = line.len() >= 3 && (line.bytes().all(|b| b == b'-') || line.bytes().all(|b| b == b'='));
        if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') || marker || rule {
            return format!("\\{line}");
        }
        line.to_string()
    };
    text.split('\n').map(fix).collect::<Vec<_>>().join("\n")
}

pub fn text(doc: &Document) -> String {
    let mut out = String::new();
    let mut prev_list = false;
    for block in &doc.blocks {
        let is_list = matches!(block.kind, BlockKind::ListItem { .. });
        if !out.is_empty() {
            out.push_str(if is_list && prev_list { "\n" } else { "\n\n" });
        }
        prev_list = is_list;
        match &block.kind {
            BlockKind::Heading { spans, .. } | BlockKind::Paragraph { spans } | BlockKind::Quote { spans } => {
                out.push_str(&plain_text(spans));
            }
            BlockKind::ListItem { level, number, spans } => {
                out.push_str(&"  ".repeat(*level as usize));
                match number {
                    Some(n) => {
                        let _ = write!(out, "{n}. ");
                    }
                    None => out.push_str("- "),
                }
                out.push_str(&plain_text(spans));
            }
            BlockKind::Code { text, .. } => out.push_str(text.trim_end()),
            BlockKind::Table { rows, .. } => {
                let lines: Vec<String> = table_grid(rows)
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|c| c.map_or(String::new(), |c| plain_text(&c.spans).replace(['\n', '\t'], " ")))
                            .collect::<Vec<_>>()
                            .join("\t")
                    })
                    .collect();
                out.push_str(&lines.join("\n"));
            }
            BlockKind::Image { alt } => {
                let _ = write!(out, "[Image: {alt}]");
            }
        }
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub fn html(doc: &Document) -> String {
    let title = doc.metadata.title.as_deref().unwrap_or("Document");
    let mut out = format!("<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>{}</title>\n</head>\n<body>\n", esc(title));
    // Open lists, as (tag, level).
    let mut lists: Vec<&'static str> = Vec::new();
    for block in &doc.blocks {
        if let BlockKind::ListItem { level, number, spans } = &block.kind {
            let tag = if number.is_some() { "ol" } else { "ul" };
            let depth = *level as usize + 1;
            while lists.len() > depth || (lists.len() == depth && lists[depth - 1] != tag) {
                let _ = writeln!(out, "</li></{}>", lists.pop().unwrap_or("ul"));
            }
            if lists.len() == depth {
                out.push_str("</li>\n");
            }
            while lists.len() < depth {
                match number {
                    Some(n) if lists.len() + 1 == depth && *n != 1 => {
                        let _ = writeln!(out, "<ol start=\"{n}\">");
                    }
                    _ => {
                        let _ = writeln!(out, "<{tag}>");
                    }
                }
                lists.push(tag);
                if lists.len() < depth {
                    out.push_str("<li>");
                }
            }
            let _ = write!(out, "<li>{}", inline_html(spans));
            continue;
        }
        while let Some(tag) = lists.pop() {
            let _ = writeln!(out, "</li></{tag}>");
        }
        match &block.kind {
            BlockKind::Heading { level, spans } => {
                let l = (*level).clamp(1, 6);
                let _ = writeln!(out, "<h{l}>{}</h{l}>", inline_html(spans));
            }
            BlockKind::Paragraph { spans } => {
                let _ = writeln!(out, "<p>{}</p>", inline_html(spans));
            }
            BlockKind::Quote { spans } => {
                let _ = writeln!(out, "<blockquote><p>{}</p></blockquote>", inline_html(spans));
            }
            BlockKind::Code { text, .. } => {
                let _ = writeln!(out, "<pre><code>{}</code></pre>", esc(text));
            }
            BlockKind::Table { header, rows } => {
                out.push_str("<table>\n");
                for (i, row) in rows.iter().enumerate() {
                    let tag = if *header && i == 0 { "th" } else { "td" };
                    out.push_str("<tr>");
                    for cell in row {
                        let _ = write!(out, "<{tag}");
                        if cell.colspan > 1 {
                            let _ = write!(out, " colspan=\"{}\"", cell.colspan);
                        }
                        if cell.rowspan > 1 {
                            let _ = write!(out, " rowspan=\"{}\"", cell.rowspan);
                        }
                        let _ = write!(out, ">{}</{tag}>", inline_html(&cell.spans));
                    }
                    out.push_str("</tr>\n");
                }
                out.push_str("</table>\n");
            }
            BlockKind::Image { alt } => {
                let _ = writeln!(out, "<p><em>[Image: {}]</em></p>", esc(alt));
            }
            BlockKind::ListItem { .. } => {}
        }
    }
    while let Some(tag) = lists.pop() {
        let _ = writeln!(out, "</li></{tag}>");
    }
    out.push_str("</body>\n</html>\n");
    out
}

fn inline_html(spans: &[Span]) -> String {
    let mut out = String::new();
    for s in spans {
        let mut t = esc(&s.text).replace('\n', "<br>");
        if s.code {
            t = format!("<code>{t}</code>");
        }
        if s.italic {
            t = format!("<em>{t}</em>");
        }
        if s.bold {
            t = format!("<strong>{t}</strong>");
        }
        if let Some(url) = &s.link {
            t = format!("<a href=\"{}\">{t}</a>", esc(url));
        }
        out.push_str(&t);
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Links that are safe to put in output that may be shown in a browser.
pub(crate) fn safe_link(url: &str) -> Option<String> {
    let url = url.trim();
    let lower: String = url.chars().take(16).collect::<String>().to_ascii_lowercase();
    let scheme_ok = ["http://", "https://", "mailto:", "tel:", "ftp://"].iter().any(|s| lower.starts_with(s));
    let relative = !url.split(['/', '?', '#']).next().unwrap_or("").contains(':');
    ((scheme_ok || relative) && !url.is_empty() && !url.starts_with('#')).then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(kinds: Vec<BlockKind>) -> Document {
        Document { blocks: kinds.into_iter().map(|k| Block::new(None, k)).collect(), ..Document::default() }
    }
    fn para(t: &str) -> BlockKind {
        BlockKind::Paragraph { spans: vec![Span::plain(t)] }
    }
    fn item(level: u8, number: Option<u32>, t: &str) -> BlockKind {
        BlockKind::ListItem { level, number, spans: vec![Span::plain(t)] }
    }

    #[test]
    fn escapes_only_what_matters() {
        assert_eq!(markdown(&doc(vec![para("snake_case 2 * 3 a < b <b>")])), "snake_case 2 * 3 a < b \\<b>\n");
        assert_eq!(markdown(&doc(vec![para("1. not a list")])), "1\\. not a list\n");
        assert_eq!(markdown(&doc(vec![para("# not a heading")])), "\\# not a heading\n");
    }

    #[test]
    fn tables_escape_pipes_and_pad_short_rows() {
        let rows = vec![vec![Cell::text("a|b"), Cell::text("c")], vec![Cell::text("1\n2")]];
        let md = markdown(&doc(vec![BlockKind::Table { header: true, rows }]));
        assert_eq!(md, "| a\\|b | c |\n| --- | --- |\n| 1<br>2 |  |\n");
    }

    #[test]
    fn html_nests_lists_and_closes_them() {
        let h = html(&doc(vec![item(0, None, "a"), item(1, Some(1), "b"), item(0, None, "c"), para("<x>")]));
        for tag in ["ul", "ol", "li"] {
            assert_eq!(h.matches(&format!("<{tag}>")).count(), h.matches(&format!("</{tag}>")).count(), "{tag}: {h}");
        }
        assert!(h.contains("&lt;x&gt;"));
    }

    #[test]
    fn dangerous_links_are_dropped() {
        assert_eq!(safe_link(" JavaScript:alert(1)"), None);
        assert_eq!(safe_link("data:text/html,x"), None);
        assert!(safe_link("/a?b=c:d").is_some());
        assert!(safe_link("https://e.com").is_some());
    }
}
