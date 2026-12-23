//! Turns the lines of all pages into headings, paragraphs, lists and code.

use super::layout::{Item, Line, Page, join_lines, join_spans};
use crate::model::*;
use std::collections::{HashMap, HashSet};

pub fn document(mut pages: Vec<Page>, keep_boilerplate: bool) -> Document {
    let mut doc = Document::default();
    warnings(&pages, &mut doc.warnings);
    if !keep_boilerplate {
        remove_boilerplate(&mut pages);
    }
    let stats = Stats::new(&pages);
    let mut b = Builder { height: 0.0, stats, out: Vec::new(), group: Vec::new(), page: 0, list: Vec::new(), after: None };
    for page in pages {
        b.page = page.number;
        b.height = page.height;
        b.after = None;
        for item in page.items {
            match item {
                Item::Line(l) => b.line(l, page.number),
                Item::Table { rows } => {
                    b.close();
                    b.list.clear();
                    b.after = None;
                    b.push(page.number, BlockKind::Table { header: rows.len() > 1, rows });
                }
            }
        }
        b.close();
    }
    doc.blocks = join_across_pages(b.out);
    doc
}

impl Page {
    /// The fonts do not say which characters they show.
    pub fn hides_text(&self) -> bool {
        let known = self.items.iter().map(|i| if let Item::Line(l) = i { l.text.len() } else { 50 }).sum::<usize>();
        self.unknown > 20 && self.unknown > known / 5
    }
}

fn warnings(pages: &[Page], out: &mut Vec<String>) {
    let list = |test: &dyn Fn(&Page) -> bool| -> Option<String> {
        let hit: Vec<u32> = pages.iter().filter(|p| test(p)).map(|p| p.number).collect();
        let more = hit.len().saturating_sub(10);
        let names: Vec<String> = hit.iter().take(10).map(u32::to_string).collect();
        let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
        (!hit.is_empty()).then(|| format!("{}{tail}", names.join(", ")))
    };
    if let Some(p) = list(&|p| p.scanned) {
        out.push(format!("These pages are images without text and need OCR first: {p}."));
    }
    if let Some(p) = list(&|p| p.ocr) {
        out.push(format!("These pages are images. Their text was recognised and can contain mistakes: {p}."));
    }
    if let Some(p) = list(&Page::hides_text) {
        out.push(format!("The fonts on these pages hide some characters, so text is missing: {p}."));
    }
}

/// Removes page numbers and lines that repeat at the top or bottom of many pages.
fn remove_boilerplate(pages: &mut [Page]) {
    fn edge(l: &Line, height: f32) -> Option<u8> {
        if l.y < height * 0.1 {
            Some(0)
        } else if l.y - l.size > height * 0.9 {
            Some(1)
        } else {
            None
        }
    }
    // Digits change from page to page, so compare without them.
    let key = |l: &Line| -> String {
        let mut k = String::new();
        for c in l.text.chars().filter(|c| !c.is_whitespace()) {
            if !c.is_ascii_digit() {
                k.extend(c.to_lowercase());
            } else if !k.ends_with('#') {
                k.push('#');
            }
        }
        k
    };
    let mut seen: HashMap<(u8, String), HashSet<u32>> = HashMap::new();
    for p in pages.iter() {
        for item in &p.items {
            if let Item::Line(l) = item
                && let Some(e) = edge(l, p.height)
            {
                seen.entry((e, key(l))).or_default().insert(p.number);
            }
        }
    }
    let need = (pages.len() * 3 / 10).max(3);
    let count = pages.len();
    for p in pages {
        let (height, number) = (p.height, p.number);
        p.items.retain(|item| {
            let Item::Line(l) = item else { return true };
            let Some(e) = edge(l, height) else { return true };
            let k = key(l);
            let bare = k.trim_matches(|c: char| !c.is_alphanumeric() && c != '#');
            let page_number =
                matches!(bare, "page#" | "page#of#" | "#of#" | "#/#") || (bare == "#" && count > 1 && l.text.contains(&number.to_string()));
            !page_number && seen.get(&(e, k)).is_none_or(|s| s.len() < need)
        });
    }
}

struct Stats {
    body: f32,
    /// Usual distance between lines, as a multiple of the font size.
    leading: f32,
    /// Heading sizes, largest first.
    headings: Vec<f32>,
    /// Bold carries no meaning in a document that is mostly bold.
    bold_matters: bool,
}

impl Stats {
    fn new(pages: &[Page]) -> Self {
        let lines: Vec<&Line> = pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                Item::Line(l) => Some(l),
                Item::Table { .. } => None,
            })
            .collect();
        let half = |s: f32| (s * 2.0).round() as i32;
        let mut sizes: HashMap<i32, usize> = HashMap::new();
        for l in lines.iter().filter(|l| !l.mono) {
            *sizes.entry(half(l.size)).or_default() += l.text.len();
        }
        let body = sizes.iter().max_by_key(|(s, n)| (**n, -**s)).map_or(10.0, |(s, _)| *s as f32 / 2.0);

        let mut steps: HashMap<i32, usize> = HashMap::new();
        for w in lines.windows(2) {
            let ratio = (w[1].y - w[0].y) / w[1].size;
            if w[0].region == w[1].region && (w[0].size - w[1].size).abs() < 0.3 && (0.9..2.6).contains(&ratio) {
                *steps.entry((ratio * 20.0).round() as i32).or_default() += 1;
            }
        }
        let leading = steps.iter().max_by_key(|(r, n)| (**n, -**r)).map_or(1.2, |(r, _)| *r as f32 / 20.0);

        let total: usize = lines.iter().map(|l| l.text.len()).sum();
        let mut large: Vec<(f32, usize)> = Vec::new();
        for l in lines.iter().filter(|l| !l.mono && l.size > body * 1.08 && l.text.chars().any(char::is_alphabetic)) {
            match large.iter_mut().find(|s| (s.0 - l.size).abs() < 0.6) {
                Some(s) => s.1 += l.text.len(),
                None => large.push((l.size, l.text.len())),
            }
        }
        // A size used for much of the text is not a heading size.
        let mut headings: Vec<f32> = large.into_iter().filter(|s| s.1 * 5 < total.max(200)).map(|s| s.0).collect();
        headings.sort_by(|a, b| b.total_cmp(a));
        let bold: usize = lines.iter().filter(|l| l.bold).map(|l| l.text.len()).sum();
        Self { body, leading, headings, bold_matters: bold * 3 < total.max(1) }
    }

    fn heading_size(&self, l: &Line) -> Option<u8> {
        if l.mono {
            return None;
        }
        self.headings.iter().position(|s| (s - l.size).abs() < 0.6).map(|i| (i + 1).min(6) as u8)
    }
}

const BULLETS: &str = "•◦▪▫‣⁃∙·○■□➢➤✓✔❖–—-*";

pub(super) fn is_bullet(c: char) -> bool {
    BULLETS.contains(c)
}

/// Recognises `•`, `-`, `1.`, `(2)` and `a)` at the start of a line.
/// Returns the number, if any, and the length of the marker in bytes.
pub(super) fn list_marker(text: &str) -> Option<(Option<u32>, usize)> {
    let first = text.chars().next()?;
    let rest = &text[first.len_utf8()..];
    if is_bullet(first) {
        let glued = "•◦▪▫‣⁃➢➤❖".contains(first) && !rest.is_empty();
        return (rest.starts_with(' ') || glued).then(|| (None, first.len_utf8()));
    }
    let open = usize::from(first == '(');
    let digits = text[open..].bytes().take_while(u8::is_ascii_digit).count();
    let end = open + digits;
    let closes = |i: usize| match text.as_bytes().get(i) {
        Some(b')') => true,
        Some(b'.') => open == 0,
        _ => false,
    };
    if (1..=3).contains(&digits) && closes(end) && text[end + 1..].starts_with(' ') {
        return Some((text[open..end].parse().ok(), end + 1));
    }
    None
}

/// "Figure 2.1: Results" describes a picture or table and is not a section title.
fn is_caption(text: &str) -> bool {
    let lower = text.trim_start().to_lowercase();
    let word = lower.split(|c: char| !c.is_alphabetic()).next().unwrap_or("");
    let rest = lower[word.len()..].trim_start_matches(['.', ' ']);
    let named = matches!(
        word,
        "figure" | "fig" | "table" | "chart" | "exhibit" | "graph" | "diagram" | "abbildung" | "tabelle" | "tableau" | "figura" | "tabla"
    );
    named && (rest.starts_with(|c: char| c.is_ascii_digit()) || rest.starts_with(':'))
}

struct Builder {
    /// Height of the current page.
    height: f32,
    stats: Stats,
    out: Vec<Block>,
    group: Vec<Line>,
    page: u32,
    /// Left edges and last numbers of the open lists, outermost first.
    list: Vec<(f32, Option<u32>)>,
    /// Region and position where the last group ended, to judge what follows it.
    after: Option<(u32, f32)>,
}

impl Builder {
    fn push(&mut self, page: u32, mut kind: BlockKind) {
        // A section number set apart from its title belongs to it.
        if let (BlockKind::Heading { spans, .. }, Some(prev)) = (&mut kind, self.out.last())
            && let BlockKind::Paragraph { spans: number } = &prev.kind
        {
            let text = plain_text(number);
            let digits = text.trim_end_matches('.').split('.').all(|p| (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
            if digits && prev.page == Some(page) {
                let title = std::mem::take(spans);
                *spans = number.clone();
                join_spans(spans, &title);
                *spans = normalize(std::mem::take(spans));
                self.out.pop();
            }
        }
        self.out.push(Block::new(Some(page), kind));
    }

    fn line(&mut self, line: Line, page: u32) {
        if self.group.last().is_some_and(|prev| !self.continues(prev, &line)) {
            self.close();
        }
        self.page = page;
        self.group.push(line);
    }

    fn starts_item(&self, line: &Line, new_paragraph: bool) -> bool {
        match list_marker(&line.text) {
            Some((None, _)) => new_paragraph || !line.text.starts_with(['-', '–', '—', '*', '·']) || !self.list.is_empty(),
            // "in\n12. The" is not a list, so numbers must start at one or follow on.
            Some((Some(n), _)) => {
                new_paragraph || n == 1 || self.list.iter().any(|l| l.1.is_some_and(|p| p + 1 == n)) || self.group_number() == Some(n.wrapping_sub(1))
            }
            None => false,
        }
    }

    fn group_number(&self) -> Option<u32> {
        self.group.first().and_then(|l| list_marker(&l.text)).and_then(|m| m.0)
    }

    fn continues(&self, prev: &Line, line: &Line) -> bool {
        let first = &self.group[0];
        if prev.region != line.region || prev.mono != line.mono {
            return false;
        }
        let step = line.y - prev.y;
        if line.mono {
            return step > 0.0 && step < line.size * 3.2;
        }
        let s = &self.stats;
        if (prev.size - line.size).abs() > line.size.max(prev.size) * 0.08 || s.heading_size(prev) != s.heading_size(line) {
            return false;
        }
        let limit = if s.heading_size(line).is_some() { (s.leading * 1.12).max(1.45) } else { (s.leading * 1.18).clamp(1.25, 2.1) };
        if step <= 0.0 || step > line.size * limit {
            return false;
        }
        if s.heading_size(line).is_some() {
            return true;
        }
        if self.starts_item(line, false) {
            return false;
        }
        if s.bold_matters
            && prev.bold != line.bold
            && (prev.bold && self.group.iter().all(|l| l.bold) || line.bold && prev.x1 < prev.region_x1 - prev.size * 4.0)
        {
            return false;
        }
        // If the next word would have fitted, the line was ended on purpose.
        let width = (line.region_x1 - line.region_x0).max(1.0);
        let chars = line.text.chars().count().max(1) as f32;
        let word = line.text.split(' ').next().map_or(0, |w| w.chars().count()) as f32 * (line.x1 - line.x0) / chars;
        let room = line.region_x1 - prev.x1;
        let centred = ((prev.x0 + prev.x1) - (line.x0 + line.x1)).abs() < 3.0 && (prev.x0 - line.x0).abs() > 3.0;
        if room > word + line.size * 0.5 + width * 0.08 && !centred {
            return false;
        }
        // An indented first line starts a paragraph, except below a hanging first line.
        let hanging = list_marker(&first.text).is_some() || first.x0 < prev.x0 - 1.0;
        !(line.x0 > prev.x0 + line.size * 0.8 && self.group.len() > 1 - usize::from(prev.x0 <= prev.region_x0 + 1.0) && !hanging && !centred)
    }

    fn close(&mut self) {
        let group = std::mem::take(&mut self.group);
        let Some(first) = group.first() else { return };
        let page = self.page;
        let last = &group[group.len() - 1];
        let gap = match self.after {
            Some((region, y)) if region == first.region => first.y - y > first.size * self.stats.leading * 1.15,
            _ => true,
        };
        self.after = Some((last.region, last.y));

        if first.mono {
            self.list.clear();
            return self.push(page, BlockKind::Code { language: None, text: code_text(&group) });
        }
        let text_len: usize = group.iter().map(|l| l.text.chars().count()).sum();
        let has_words = group.iter().any(|l| l.text.chars().filter(|c| c.is_alphabetic()).count() >= 2);
        let marker = list_marker(&first.text);
        let text = || group.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" ");
        // Nothing follows a line at the foot of a page, and lines with a page number at the top are headers.
        let numbered = |t: &str| t.split(' ').next_back().is_some_and(|w| w.parse::<u32>().is_ok()) && !t.starts_with(|c: char| c.is_ascii_digit());
        let edge = first.size < self.stats.body * 1.15 && first.y > self.height * 0.92 || first.y < self.height * 0.08 && numbered(&text());
        // The end of a sentence in larger type is not a title.
        let tail = text().ends_with('.') && text().starts_with(char::is_lowercase);
        let never = first.sideways || edge || tail || is_caption(&first.text);
        if matches!(text().to_lowercase().as_str(), "contents" | "table of contents") {
            self.list.clear();
            return self.push(page, BlockKind::Heading { level: 1, spans: join_lines(group.iter()) });
        }
        if has_words && !never && text_len <= 220 && group.len() <= 4 {
            if let Some(level) = self.stats.heading_size(first)
                && !matches!(marker, Some((None, _)))
            {
                self.list.clear();
                return self.push(page, BlockKind::Heading { level, spans: join_lines(group.iter()) });
            }
            let ends_open = last.text.ends_with(['.', ',', ';']);
            let in_list = marker.is_some() && !self.list.is_empty();
            if self.stats.bold_matters
                && group.iter().all(|l| l.bold && l.pieces < 3)
                && group.len() <= 2
                && text_len <= 120
                && gap
                && !ends_open
                && !in_list
                && first.size >= self.stats.body * 0.95
                && !matches!(marker, Some((None, _)))
            {
                self.list.clear();
                let level = (self.stats.headings.len() + 1).min(6) as u8;
                return self.push(page, BlockKind::Heading { level, spans: join_lines(group.iter()) });
            }
        }
        if let Some((number, len)) = marker.filter(|_| self.starts_item(first, true)) {
            while self.list.last().is_some_and(|l| l.0 > first.x0 + first.size * 0.5) {
                self.list.pop();
            }
            match self.list.last_mut() {
                Some(l) if (l.0 - first.x0).abs() <= first.size * 0.5 => l.1 = number,
                _ => self.list.push((first.x0, number)),
            }
            let level = (self.list.len() - 1).min(8) as u8;
            let mut spans = join_lines(group.iter());
            strip_prefix(&mut spans, len);
            let spans = normalize(spans);
            if !spans.is_empty() {
                self.push(page, BlockKind::ListItem { level, number, spans });
            }
            return;
        }
        self.list.clear();
        let spans = join_lines(group.iter());
        if !spans.is_empty() {
            self.push(page, BlockKind::Paragraph { spans });
        }
    }
}

fn strip_prefix(spans: &mut [Span], mut len: usize) {
    for s in spans {
        let cut = len.min(s.text.len());
        if s.text.is_char_boundary(cut) {
            s.text.drain(..cut);
        }
        len -= cut;
        if len == 0 {
            break;
        }
    }
}

/// Restores indentation and blank lines from positions.
fn code_text(lines: &[Line]) -> String {
    let left = lines.iter().map(|l| l.x0).fold(f32::MAX, f32::min);
    let mut steps: Vec<f32> = lines.windows(2).map(|w| w[1].y - w[0].y).collect();
    steps.sort_by(f32::total_cmp);
    let usual = steps.get(steps.len() / 3).copied().unwrap_or(0.0);
    let mut out = String::new();
    let mut prev: Option<f32> = None;
    for l in lines {
        if let Some(y) = prev {
            out.push('\n');
            if l.y - y > usual * 1.7 {
                out.push('\n');
            }
        }
        prev = Some(l.y);
        let indent = ((l.x0 - left) / l.pitch).round().clamp(0.0, 200.0) as usize;
        out.push_str(&" ".repeat(indent));
        out.push_str(&l.text);
    }
    out
}

/// Continues paragraphs and tables that were cut by a column or page end.
fn join_across_pages(blocks: Vec<Block>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    for block in blocks {
        if let Some(prev) = out.last_mut() {
            match (&mut prev.kind, &block.kind) {
                (BlockKind::Paragraph { spans: a } | BlockKind::ListItem { spans: a, .. }, BlockKind::Paragraph { spans: b }) => {
                    let end = plain_text(a).chars().last().unwrap_or('.');
                    let start = plain_text(b).chars().next().unwrap_or('A');
                    if start.is_lowercase() && (end.is_alphanumeric() || matches!(end, ',' | '-' | '‐')) {
                        join_spans(a, b);
                        *a = normalize(std::mem::take(a));
                        continue;
                    }
                }
                (BlockKind::Table { rows: a, .. }, BlockKind::Table { rows: b, .. }) if prev.page < block.page => {
                    let width = |r: &[Vec<Cell>]| r.first().map_or(0, |r| r.iter().map(|c| c.colspan).sum::<u32>());
                    if width(a) == width(b) {
                        let repeat = usize::from(a.first() == b.first());
                        a.extend(b.iter().skip(repeat).cloned());
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(block);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{is_caption, list_marker};

    #[test]
    fn captions() {
        for t in ["Figure 2.1: Size", "Fig. 3 Size", "Table: Size", "TABLE 4"] {
            assert!(is_caption(t), "{t}");
        }
        for t in ["Table of Contents", "Figures", "Charting a course", "3 Tables"] {
            assert!(!is_caption(t), "{t}");
        }
    }

    #[test]
    fn markers() {
        assert_eq!(list_marker("• a"), Some((None, 3)));
        assert_eq!(list_marker("- a"), Some((None, 1)));
        assert_eq!(list_marker("-5 degrees"), None);
        assert_eq!(list_marker("12. a"), Some((Some(12), 3)));
        assert_eq!(list_marker("(3) a"), Some((Some(3), 3)));
        assert_eq!(list_marker("3.5 a"), None);
        assert_eq!(list_marker("2024. a"), None);
    }
}
