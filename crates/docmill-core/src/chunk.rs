//! Splits a document into pieces sized for embedding, without cutting tables or sentences badly.

use crate::model::*;
use crate::render::block_markdown;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chunk {
    pub index: usize,
    /// The headings this chunk sits under, outermost first.
    pub headings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_start: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_end: Option<u32>,
    pub text: String,
}

/// Splits `doc` into chunks of at most about `max_chars` characters each.
/// Chunks never cross a heading. A single unbreakable line may exceed the limit.
pub fn chunks(doc: &Document, max_chars: usize) -> Vec<Chunk> {
    let max = max_chars.max(100);
    let mut out: Vec<Chunk> = Vec::new();
    let mut path: Vec<(u8, String)> = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0;
    let mut pages: (Option<u32>, Option<u32>) = (None, None);

    let mut flush = |cur: &mut String, cur_len: &mut usize, pages: &mut (Option<u32>, Option<u32>), path: &[(u8, String)]| {
        if !cur.trim().is_empty() {
            out.push(Chunk {
                index: out.len(),
                headings: path.iter().map(|p| p.1.clone()).collect(),
                page_start: pages.0,
                page_end: pages.1,
                text: std::mem::take(cur),
            });
        }
        cur.clear();
        *cur_len = 0;
        *pages = (None, None);
    };

    for block in &doc.blocks {
        if let BlockKind::Heading { level, spans } = &block.kind {
            flush(&mut cur, &mut cur_len, &mut pages, &path);
            path.retain(|p| p.0 < *level);
            path.push((*level, plain_text(spans).replace('\n', " ")));
            continue;
        }
        for piece in split(&block.kind, max) {
            let len = piece.chars().count();
            if cur_len > 0 && cur_len + len + 2 > max {
                flush(&mut cur, &mut cur_len, &mut pages, &path);
            }
            if cur_len > 0 {
                cur.push_str("\n\n");
                cur_len += 2;
            }
            cur.push_str(&piece);
            cur_len += len;
            pages.0 = pages.0.or(block.page);
            pages.1 = block.page.or(pages.1);
        }
    }
    flush(&mut cur, &mut cur_len, &mut pages, &path);
    out
}

fn split(kind: &BlockKind, max: usize) -> Vec<String> {
    let whole = block_markdown(kind);
    if whole.chars().count() <= max {
        return vec![whole];
    }
    match kind {
        // Every part of a long table repeats the header, so it can be understood alone.
        BlockKind::Table { .. } => {
            let lines: Vec<&str> = whole.lines().collect();
            let head = lines[..2.min(lines.len())].join("\n");
            pack(lines.iter().skip(2).map(|l| l.to_string()), max.saturating_sub(head.chars().count() + 1).max(1), "\n")
                .into_iter()
                .map(|p| format!("{head}\n{p}"))
                .collect()
        }
        BlockKind::Code { text, language } => pack(text.lines().map(str::to_string), max.saturating_sub(8).max(1), "\n")
            .into_iter()
            .map(|p| block_markdown(&BlockKind::Code { text: p, language: language.clone() }))
            .collect(),
        _ => pack(sentences(&whole, max).into_iter(), max, " "),
    }
}

fn pack(parts: impl Iterator<Item = String>, max: usize, sep: &str) -> Vec<String> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for part in parts {
        let len = part.chars().count();
        match out.last_mut() {
            Some((cur, n)) if *n + len + sep.len() <= max => {
                cur.push_str(sep);
                cur.push_str(&part);
                *n += len + sep.len();
            }
            _ => out.push((part, len)),
        }
    }
    out.into_iter().map(|p| p.0).collect()
}

/// Splits into sentences; a sentence longer than `max` is split into words, then characters.
fn sentences(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev = ' ';
    for (i, c) in text.char_indices() {
        let cjk_end = matches!(prev, '。' | '！' | '？');
        if (c.is_whitespace() && matches!(prev, '.' | '!' | '?' | ';' | ':')) || c == '\n' || cjk_end {
            out.push(text[start..i].trim().to_string());
            start = i;
        }
        prev = c;
    }
    out.push(text[start..].trim().to_string());
    out.retain(|s| !s.is_empty());
    out.into_iter()
        .flat_map(|s| {
            if s.chars().count() <= max {
                return vec![s];
            }
            let words = s.split_whitespace().flat_map(|w| {
                let chars: Vec<char> = w.chars().collect();
                chars.chunks(max).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>()
            });
            pack(words, max, " ")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(kinds: Vec<BlockKind>) -> Document {
        let blocks = kinds.into_iter().enumerate().map(|(i, k)| Block::new(Some(i as u32 + 1), k)).collect();
        Document { blocks, ..Document::default() }
    }

    #[test]
    fn chunks_carry_their_heading_path_and_pages() {
        let h = |level, t: &str| BlockKind::Heading { level, spans: vec![Span::plain(t)] };
        let p = |t: &str| BlockKind::Paragraph { spans: vec![Span::plain(t)] };
        let c = chunks(&doc(vec![h(1, "A"), h(2, "B"), p("one"), p("two"), h(2, "C"), p("three")]), 500);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].headings, ["A", "B"]);
        assert_eq!(c[0].text, "one\n\ntwo");
        assert_eq!((c[0].page_start, c[0].page_end), (Some(3), Some(4)));
        assert_eq!(c[1].headings, ["A", "C"]);
    }

    #[test]
    fn long_content_respects_the_limit_and_loses_nothing() {
        let text = "Word number one is here. ".repeat(100) + &"x".repeat(700);
        let c = chunks(&doc(vec![BlockKind::Paragraph { spans: vec![Span::plain(text.clone())] }]), 300);
        assert!(c.iter().all(|c| c.text.chars().count() <= 300));
        let strip = |s: &str| s.split_whitespace().collect::<String>();
        assert_eq!(strip(&c.iter().map(|c| c.text.as_str()).collect::<String>()), strip(&text));
    }

    #[test]
    fn split_tables_repeat_the_header() {
        let rows = (0..200).map(|i| vec![Cell::text(if i == 0 { "Name".into() } else { format!("row {i}") })]).collect();
        let c = chunks(&doc(vec![BlockKind::Table { header: true, rows }]), 400);
        assert!(c.len() > 3);
        assert!(c.iter().all(|c| c.text.starts_with("| Name |\n| --- |\n| row")));
    }
}
