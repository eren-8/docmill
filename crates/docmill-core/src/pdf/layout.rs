//! Rebuilds lines and reading order from loose characters.

use super::extract::{Char, RawPage};
use super::table;
use crate::model::{Cell, Span};
use crate::text::shift_script;

/// What a page contains, in reading order.
#[derive(Debug, Default)]
pub struct Page {
    pub number: u32,
    pub height: f32,
    pub items: Vec<Item>,
    pub scanned: bool,
    pub ocr: bool,
    pub unknown: usize,
}

#[derive(Debug)]
pub enum Item {
    Line(Line),
    Table { rows: Vec<Vec<Cell>> },
}

#[derive(Debug, Clone, Default)]
pub struct Line {
    /// Column on the page; lines in different regions never sit under each other.
    pub region: u32,
    pub region_x0: f32,
    pub region_x1: f32,
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub size: f32,
    pub spans: Vec<Span>,
    pub text: String,
    pub bold: bool,
    pub mono: bool,
    /// Pieces separated by wide gaps, as in a table row.
    pub pieces: usize,
    /// Part of text that runs in another direction than the page.
    pub sideways: bool,
    /// Width of one character in a monospaced line.
    pub pitch: f32,
}

/// Characters on one baseline without a wide gap.
#[derive(Debug, Clone)]
pub struct Seg {
    pub chars: Vec<Char>,
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub size: f32,
}

impl Seg {
    fn top(&self) -> f32 {
        self.y - self.size * 0.75
    }
    fn bottom(&self) -> f32 {
        self.y + self.size * 0.2
    }
    pub fn text_len(&self) -> usize {
        self.chars.iter().filter(|c| !c.c.is_whitespace()).count()
    }
}

pub fn analyse(raw: RawPage, number: u32) -> Page {
    let mut page = Page { number, height: raw.height, scanned: raw.scanned, ocr: raw.ocr, unknown: raw.unknown, ..Page::default() };
    let (tables, rest) = table::ruled(&raw);
    let segs = segments(rest);
    let (more, segs) = table::aligned(segs, &raw);
    let mut parts: Vec<Part> = segs.into_iter().map(Part::Seg).collect();
    parts.extend(tables.into_iter().chain(more).map(Part::Table));
    let mut region = 0;
    order(parts, &raw.links, &mut region, &mut page.items, 0);
    for chars in raw.sideways {
        region += 1;
        let from = page.items.len();
        emit(segments(chars).into_iter().map(Part::Seg).collect(), &raw.links, &mut region, &mut page.items);
        for item in &mut page.items[from..] {
            if let Item::Line(l) = item {
                l.sideways = true;
            }
        }
    }
    page
}

/// Groups characters into rows by baseline and cuts rows at wide gaps.
pub fn segments(chars: Vec<Char>) -> Vec<Seg> {
    segments_at(chars, 0.75)
}

/// Like [`segments`], cutting at gaps wider than `gap` times the font size.
pub fn segments_at(mut chars: Vec<Char>, gap: f32) -> Vec<Seg> {
    chars.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut out = Vec::new();
    let mut row: Vec<Char> = Vec::new();
    let mut flush = |row: &mut Vec<Char>| {
        row.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let mut seg: Vec<Char> = Vec::new();
        let mut end = f32::MIN;
        for c in row.drain(..) {
            if c.c == ' ' {
                // Spaces only matter between letters; a trailing one must not bridge a gap.
                if !seg.is_empty() {
                    seg.push(c);
                }
                continue;
            }
            // Some files draw letters twice to make them look bold.
            let double = seg.iter().rev().take(4).any(|p| p.c == c.c && (p.x0 - c.x0).abs() < c.size * 0.08 && (p.y - c.y).abs() < c.size * 0.08);
            if double {
                continue;
            }
            if !seg.is_empty() && c.x0 - end > c.size.max(1.0) * gap {
                push_seg(&mut out, std::mem::take(&mut seg));
            }
            end = if seg.is_empty() { c.x1 } else { end.max(c.x1) };
            seg.push(c);
        }
        push_seg(&mut out, seg);
    };
    for c in chars {
        if let Some(prev) = row.last()
            && c.y - prev.y > prev.size.min(c.size) * 0.2
        {
            flush(&mut row);
        }
        row.push(c);
    }
    flush(&mut row);
    out
}

fn push_seg(out: &mut Vec<Seg>, mut chars: Vec<Char>) {
    while chars.last().is_some_and(|c| c.c == ' ') {
        chars.pop();
    }
    if chars.is_empty() {
        return;
    }
    let x0 = chars.iter().map(|c| c.x0).fold(f32::MAX, f32::min);
    let x1 = chars.iter().map(|c| c.x1).fold(f32::MIN, f32::max);
    let size = common_size(&chars);
    let y = chars.iter().find(|c| (c.size - size).abs() < 0.1).map_or(chars[0].y, |c| c.y);
    out.push(Seg { chars, x0, x1, y, size });
}

/// The size most characters have.
fn common_size(chars: &[Char]) -> f32 {
    let mut sizes: Vec<f32> = chars.iter().filter(|c| c.c != ' ').map(|c| c.size).collect();
    sizes.sort_by(f32::total_cmp);
    let mut best = (0, 0.0);
    let mut start = 0;
    for i in 0..sizes.len() {
        if sizes[i] - sizes[start] > 0.1 {
            start = i;
        }
        if i + 1 - start > best.0 {
            best = (i + 1 - start, sizes[start]);
        }
    }
    best.1
}

enum Part {
    Seg(Seg),
    Table(table::Table),
}

impl Part {
    /// Left, top, right and bottom.
    fn bounds(&self) -> [f32; 4] {
        match self {
            Part::Seg(s) => [s.x0, s.top(), s.x1, s.bottom()],
            Part::Table(t) => t.bounds,
        }
    }
    fn middle(&self) -> f32 {
        let b = self.bounds();
        (b[1] + b[3]) / 2.0
    }
}

/// Splits a page into columns and writes the parts in the order a person would read them.
fn order(parts: Vec<Part>, links: &[String], region: &mut u32, out: &mut Vec<Item>, depth: usize) {
    let gutter = if depth < 6 { gutter(&parts) } else { None };
    let Some(x) = gutter else {
        return emit(parts, links, region, out);
    };
    // Parts that cross the gutter, such as a title, separate bands of columns.
    let (mut crossing, sides): (Vec<Part>, Vec<Part>) = parts.into_iter().partition(|p| {
        let b = p.bounds();
        b[0] < x && b[2] > x
    });
    crossing.sort_by(|a, b| a.middle().total_cmp(&b.middle()));
    let mut bands: Vec<(Vec<Part>, Vec<Part>)> = (0..=crossing.len()).map(|_| Default::default()).collect();
    for p in sides {
        let band = crossing.partition_point(|c| c.middle() < p.middle());
        if p.bounds()[2] <= x { bands[band].0.push(p) } else { bands[band].1.push(p) }
    }
    let mut single: Vec<Part> = Vec::new();
    let mut crossing = crossing.into_iter();
    for (left, right) in bands {
        // A couple of short pieces side by side are one line, not two columns.
        if rows(&left) >= 3 && rows(&right) >= 3 {
            emit(std::mem::take(&mut single), links, region, out);
            order(left, links, region, out, depth + 1);
            order(right, links, region, out, depth + 1);
        } else {
            single.extend(left);
            single.extend(right);
        }
        single.extend(crossing.next());
    }
    emit(single, links, region, out);
}

fn rows(parts: &[Part]) -> usize {
    let mut ys: Vec<f32> = parts
        .iter()
        .map(|p| match p {
            Part::Seg(s) => s.y,
            Part::Table(t) => t.bounds[1],
        })
        .collect();
    ys.sort_by(f32::total_cmp);
    ys.dedup_by(|b, a| *b - *a < 4.0);
    // A table fills a column on its own.
    ys.len() + 3 * parts.iter().filter(|p| matches!(p, Part::Table(_))).count()
}

/// Finds the vertical strip that best separates two columns.
fn gutter(parts: &[Part]) -> Option<f32> {
    if parts.len() < 6 {
        return None;
    }
    let boxes: Vec<[f32; 4]> = parts.iter().map(Part::bounds).collect();
    let mut starts: Vec<f32> = boxes.iter().map(|b| b[0]).collect();
    starts.sort_by(f32::total_cmp);
    starts.dedup_by(|b, a| *b - *a < 2.0);
    let mut best: Option<(i64, f32)> = None;
    for start in starts.into_iter().take(400) {
        let x = start - 1.0;
        let (mut left, mut right, mut cross) = (0i64, 0i64, 0i64);
        let mut left_edge = f32::MIN;
        for b in &boxes {
            if b[2] <= x {
                left += 1;
                left_edge = left_edge.max(b[2]);
            } else if b[0] >= x {
                right += 1;
            } else {
                cross += 1;
            }
        }
        let few = left.min(right);
        if few < 4 || cross * 2 > left + right {
            continue;
        }
        // Prefer balanced sides, few crossings, then the wider strip.
        let score = few * 100 - cross * 60 + ((x - left_edge) as i64).clamp(0, 50);
        if best.is_none_or(|b| score > b.0) {
            best = Some((score, (x + left_edge) / 2.0));
        }
    }
    best.filter(|b| b.0 > 0).map(|b| b.1)
}

/// Writes one column: joins pieces of the same line and sorts from top to bottom.
fn emit(parts: Vec<Part>, links: &[String], region: &mut u32, out: &mut Vec<Item>) {
    if parts.is_empty() {
        return;
    }
    *region += 1;
    let mut segs = Vec::new();
    let mut placed: Vec<(f32, Item)> = Vec::new();
    for p in parts {
        match p {
            Part::Seg(s) => segs.push(s),
            Part::Table(t) if t.contents().is_some() => {
                // Each line gets a region of its own, so that the entries stay apart.
                for seg in t.contents().into_iter().flatten() {
                    *region += 1;
                    let mut line = make_line(seg, links);
                    (line.region, line.region_x0, line.region_x1) = (*region, line.x0, line.x1);
                    placed.push((line.y - line.size * 0.75, Item::Line(line)));
                }
                *region += 1;
            }
            Part::Table(t) => placed.push((t.bounds[1], Item::Table { rows: t.cells(links) })),
        }
    }
    let lines = lines(segs);
    let x0 = lines.iter().map(|s| s.x0).fold(f32::MAX, f32::min);
    let x1 = lines.iter().map(|s| s.x1).fold(f32::MIN, f32::max);
    for seg in lines {
        let mut line = make_line(seg, links);
        (line.region, line.region_x0, line.region_x1) = (*region, x0, x1);
        placed.push((line.y - line.size * 0.75, Item::Line(line)));
    }
    placed.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.extend(placed.into_iter().map(|p| p.1));
}

/// Joins segments that overlap vertically, so raised and lowered text returns to its line.
pub fn lines(mut segs: Vec<Seg>) -> Vec<Seg> {
    segs.sort_by(|a, b| b.size.total_cmp(&a.size).then(a.y.total_cmp(&b.y)));
    let mut lines: Vec<Seg> = Vec::new();
    // Lines by vertical position, so each segment is compared only with its neighbours.
    let mut buckets: std::collections::HashMap<i32, Vec<usize>> = Default::default();
    const STEP: f32 = 8.0;
    for s in segs {
        let mid = (s.top() + s.bottom()) / 2.0;
        let found = buckets.get(&((mid / STEP) as i32)).into_iter().flatten().copied().find(|&i| {
            let l = &lines[i];
            let overlap = l.bottom().min(s.bottom()) - l.top().max(s.top());
            let near = if s.size < l.size * 0.85 { s.x0 - l.x1 < l.size && l.x0 - s.x1 < l.size } else { true };
            overlap > 0.5 * (s.bottom() - s.top()) && near
        });
        if let Some(i) = found {
            let l = &mut lines[i];
            l.x0 = l.x0.min(s.x0);
            l.x1 = l.x1.max(s.x1);
            l.chars.extend(s.chars);
        } else {
            for b in (s.top() / STEP) as i32..=(s.bottom() / STEP) as i32 {
                buckets.entry(b).or_default().push(lines.len());
            }
            lines.push(s);
        }
    }
    for l in &mut lines {
        l.chars.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    }
    lines.sort_by(|a, b| a.y.total_cmp(&b.y));
    lines
}

fn is_rtl(c: char) -> bool {
    matches!(c as u32, 0x590..=0x8FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

pub fn make_line(seg: Seg, links: &[String]) -> Line {
    let mut chars = seg.chars;
    let letters = chars.iter().filter(|c| c.c.is_alphabetic()).count();
    let rtl = chars.iter().filter(|c| is_rtl(c.c)).count() * 2 > letters && letters > 0;
    if rtl {
        // Gaps can only be measured before the order changes.
        chars = right_to_left(with_spaces(chars));
    }
    // Letter-spaced text has wide gaps everywhere, so judge gaps against the usual one.
    let mut gaps: Vec<f32> = chars.windows(2).filter(|w| w[0].c != ' ' && w[1].c != ' ').map(|w| w[1].x0 - w[0].x1).collect();
    gaps.sort_by(f32::total_cmp);
    let usual = gaps.get(gaps.len() / 2).copied().unwrap_or(0.0).max(0.0);

    let mut spans: Vec<Span> = Vec::new();
    let mut end: Option<f32> = None;
    let mut space = false;
    let mut shift_run = String::new();
    let mut shift_up = false;
    let close_shift = |spans: &mut Vec<Span>, run: &mut String, up: bool| {
        if !run.is_empty() {
            let text = shift_script(run, up).into_owned();
            if let Some(s) = spans.last_mut() {
                s.text.push_str(&text);
            }
            run.clear();
        }
    };
    for c in &chars {
        if c.c == ' ' {
            space = true;
            continue;
        }
        let gap = end.map_or(0.0, |e| c.x0 - e);
        let wide = c.size * if c.mono { 0.35 } else { 0.18 };
        let needs_space = !spans.is_empty() && (space || !rtl && gap > usual + wide);
        space = false;
        end = Some(c.x1);
        let rise = seg.y - c.y;
        let small = c.size < seg.size * 0.85;
        let shifted = small && (rise > seg.size * 0.15 || rise < -seg.size * 0.08);
        let link = (c.link > 0).then(|| links.get(c.link as usize - 1).cloned()).flatten();
        let style = Span { text: String::new(), bold: c.bold, italic: c.italic, code: c.mono, link };
        let same = spans.last().is_some_and(|s| (s.bold, s.italic, s.code, &s.link) == (style.bold, style.italic, style.code, &style.link));
        if !shifted || needs_space || (rise > 0.0) != shift_up || !same {
            close_shift(&mut spans, &mut shift_run, shift_up);
        }
        if needs_space && let Some(s) = spans.last_mut() {
            s.text.push(' ');
        }
        if !same {
            spans.push(style);
        }
        if shifted {
            shift_up = rise > 0.0;
            shift_run.push(c.c);
        } else if let Some(s) = spans.last_mut() {
            s.text.push(c.c);
        }
    }
    close_shift(&mut spans, &mut shift_run, shift_up);

    let solid: Vec<&Char> = chars.iter().filter(|c| c.c != ' ').collect();
    let words = solid.iter().filter(|c| c.c.is_alphanumeric());
    let bold = words.clone().next().is_some() && words.clone().all(|c| c.bold);
    let mono = !solid.is_empty() && solid.iter().all(|c| c.mono);
    let pitch = solid.first().map_or(1.0, |c| (c.x1 - c.x0).max(0.5));
    Line {
        text: spans.iter().map(|s| s.text.as_str()).collect(),
        x0: seg.x0,
        x1: seg.x1,
        y: seg.y,
        size: seg.size,
        spans,
        bold,
        mono,
        pitch,
        pieces: 1 + solid.windows(2).filter(|w| w[1].x0 - w[0].x1 > w[0].size * 1.2).count(),
        ..Line::default()
    }
}

/// Adds a space character wherever the distance between two characters implies one.
fn with_spaces(chars: Vec<Char>) -> Vec<Char> {
    let mut out: Vec<Char> = Vec::with_capacity(chars.len());
    for c in chars {
        if let Some(p) = out.last().copied().filter(|p| p.c != ' ' && c.c != ' ' && c.x0 - p.x1 > c.size * 0.18) {
            out.push(Char { c: ' ', x0: p.x1, x1: c.x0, ..p });
        }
        out.push(c);
    }
    out
}

/// Characters arrive from left to right; right-to-left text is read the other way,
/// except for numbers and Latin words inside it.
fn right_to_left(chars: Vec<Char>) -> Vec<Char> {
    let mut out = Vec::with_capacity(chars.len());
    let mut ltr: Vec<Char> = Vec::new();
    // Characters that belong to the left-to-right run only if it goes on after them.
    let mut between: Vec<Char> = Vec::new();
    for c in chars.into_iter().rev() {
        if c.c.is_alphanumeric() && !is_rtl(c.c) {
            ltr.append(&mut between);
            ltr.push(c);
        } else if !ltr.is_empty() && matches!(c.c, ' ' | '.' | ',' | ':' | '/' | '-') {
            between.push(c);
        } else {
            out.extend(ltr.drain(..).rev());
            out.append(&mut between);
            out.push(c);
        }
    }
    out.extend(ltr.drain(..).rev());
    out.append(&mut between);
    out
}

/// Joins the lines of one paragraph or table cell, undoing hyphenation.
pub fn join_lines<'a>(lines: impl Iterator<Item = &'a Line>) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for line in lines {
        join_spans(&mut out, &line.spans);
    }
    crate::model::normalize(out)
}

pub fn join_spans(out: &mut Vec<Span>, next: &[Span]) {
    let first = next.iter().find_map(|s| s.text.chars().next());
    if let (Some(prev), Some(first)) = (out.last_mut(), first) {
        let mut tail = prev.text.trim_end().chars().rev();
        let (last, before) = (tail.next().unwrap_or(' '), tail.next().unwrap_or(' '));
        let cjk = |c: char| matches!(c as u32, 0x3000..=0x30FF | 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF);
        if last == '\u{ad}' || (matches!(last, '-' | '‐') && before.is_alphabetic() && first.is_lowercase()) {
            let keep = prev.text.trim_end().len() - last.len_utf8();
            prev.text.truncate(keep);
        } else if !(cjk(last) && cjk(first)) {
            prev.text.push(' ');
        }
    }
    out.extend(next.iter().cloned());
}
