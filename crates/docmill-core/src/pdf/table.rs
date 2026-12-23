//! Finds tables, first from drawn lines, then from text that lines up in columns.

use super::extract::{Char, RawPage, Rule};
use super::layout::{Seg, join_lines, lines, make_line, segments, segments_at};
use crate::model::Cell;

const SNAP: f32 = 3.0;

pub struct Table {
    /// Left, top, right and bottom.
    pub bounds: [f32; 4],
    rows: Vec<Vec<RawCell>>,
}

struct RawCell {
    chars: Vec<Char>,
    colspan: u32,
    rowspan: u32,
}

impl Table {
    /// The rows of a table of contents: a title and an ascending page number in each.
    pub fn contents(&self) -> Option<Vec<Seg>> {
        let text = |c: &RawCell| c.chars.iter().map(|c| c.c).filter(|c| !c.is_whitespace() && *c != '.').collect::<String>();
        let mut last = 0;
        let mut out = Vec::new();
        for row in &self.rows {
            let cells: Vec<&RawCell> = row.iter().filter(|c| !text(c).is_empty()).collect();
            let [title @ .., page] = &cells[..] else { return None };
            let page = text(page);
            // The first pages often have Roman numbers.
            let roman = page.chars().all(|c| "ivxlc".contains(c)) && last == 0;
            let number: u32 = if roman { 0 } else { page.parse().ok()? };
            let letters = title.iter().any(|c| text(c).chars().filter(|c| c.is_alphabetic()).count() >= 3);
            if number < last || !letters || title.len() > 2 {
                return None;
            }
            last = number;
            let line = lines(segments(cells.iter().flat_map(|c| c.chars.iter().copied()).collect()));
            out.extend(line);
        }
        (self.rows.len() >= 4).then_some(out)
    }

    pub fn cells(self, links: &[String]) -> Vec<Vec<Cell>> {
        let cell = |c: RawCell| {
            let lines: Vec<_> = lines(segments(c.chars)).into_iter().map(|s| make_line(s, links)).collect();
            Cell { spans: join_lines(lines.iter()), colspan: c.colspan, rowspan: c.rowspan }
        };
        self.rows.into_iter().map(|r| r.into_iter().map(cell).collect()).collect()
    }
}

/// Joins pieces of the same line and sorts by position.
fn tidy(mut rules: Vec<Rule>) -> Vec<Rule> {
    rules.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.from.total_cmp(&b.from)));
    let mut out: Vec<Rule> = Vec::new();
    for r in rules {
        let same = out.iter_mut().rev().take_while(|p| r.at - p.at <= 1.5).find(|p| r.from <= p.to + SNAP && p.from <= r.to + SNAP);
        match same {
            Some(p) => {
                p.from = p.from.min(r.from);
                p.to = p.to.max(r.to);
            }
            None => out.push(r),
        }
    }
    out
}

fn cluster(mut v: Vec<f32>) -> Vec<f32> {
    v.sort_by(f32::total_cmp);
    v.dedup_by(|b, a| *b - *a <= SNAP);
    v
}

/// Returns tables drawn with lines, and the characters outside them.
pub fn ruled(page: &RawPage) -> (Vec<Table>, Vec<Char>) {
    let h = tidy(page.h_rules.clone());
    let v = tidy(page.v_rules.clone());
    let mut rest = page.chars.clone();
    let mut tables: Vec<Table> = Vec::new();
    if h.len() > 3000 || v.len() > 3000 {
        return (tables, rest);
    }
    // Lines that touch belong together.
    let mut group: Vec<usize> = (0..h.len() + v.len()).collect();
    fn root(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    for (i, a) in h.iter().enumerate() {
        for (j, b) in v.iter().enumerate() {
            let touch = b.at >= a.from - SNAP && b.at <= a.to + SNAP && a.at >= b.from - SNAP && a.at <= b.to + SNAP;
            if touch {
                let (x, y) = (root(&mut group, i), root(&mut group, h.len() + j));
                group[x] = y;
            }
        }
    }
    let mut sets: std::collections::BTreeMap<usize, (Vec<Rule>, Vec<Rule>)> = Default::default();
    for i in 0..group.len() {
        let set = sets.entry(root(&mut group, i)).or_default();
        if i < h.len() { set.0.push(h[i]) } else { set.1.push(v[i - h.len()]) }
    }
    let mut open: Vec<Rule> = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    for (hs, vs) in sets.into_values() {
        if vs.is_empty() {
            open.extend(hs);
            continue;
        }
        // Tables without outer lines still end where their inner lines end.
        let ends = |r: &[Rule]| (r.iter().map(|r| r.from).fold(f32::MAX, f32::min), r.iter().map(|r| r.to).fold(f32::MIN, f32::max));
        let mut xs: Vec<f32> = vs.iter().map(|r| r.at).collect();
        let mut ys: Vec<f32> = hs.iter().map(|r| r.at).collect();
        if !hs.is_empty() {
            let (a, b) = ends(&hs);
            xs.extend([a, b]);
        }
        let (a, b) = ends(&vs);
        ys.extend([a, b]);
        let (xs, ys) = (cluster(xs), cluster(ys));
        // A single column of boxes is a table only if its rows are separated by real lines.
        let lined = || ys.iter().filter(|y| page.drawn.iter().any(|d| (*d - **y).abs() <= SNAP)).count() * 10 >= ys.len() * 7;
        if xs.len() < 2 || xs.len() == 2 && (ys.len() < 5 || !lined()) || ys.len() < 2 || xs.len() > 100 || ys.len() > 1000 {
            continue;
        }
        frames.push(Frame { xs, ys, hs, vs });
    }
    let drawn = |ys: &[f32]| ys.iter().filter(|y| page.drawn.iter().any(|d| (*d - **y).abs() <= SNAP)).count() * 2 >= ys.len();
    frames.sort_by(|a, b| a.ys[0].total_cmp(&b.ys[0]));
    for f in join_bands(frames, &rest) {
        if let Some(t) = grid(&f.xs, &f.ys, &f.hs, &f.vs, &mut rest, drawn(&f.ys)) {
            tables.push(t);
        }
    }
    tables.extend(between_rules(open, &mut rest));
    (tables, rest)
}

struct Frame {
    xs: Vec<f32>,
    ys: Vec<f32>,
    hs: Vec<Rule>,
    vs: Vec<Rule>,
}

impl Frame {
    /// The rows between two heights, if all their text stays inside the columns.
    fn rows_between(&self, chars: &[Char], top: f32, bottom: f32) -> Option<Vec<Vec<Seg>>> {
        let (x0, x1) = (self.xs[0] - 1.0, self.xs[self.xs.len() - 1] + 1.0);
        let inside = chars.iter().filter(|c| c.x0 >= x0 && c.x1 <= x1 && c.y > top && c.y - c.size * 0.3 < bottom);
        let rows = rows_of(segments(inside.copied().collect()));
        let fits = |s: &Seg| self.xs.windows(2).any(|w| s.x0 >= w[0] - 1.0 && s.x1 <= w[1] + 1.0);
        (rows.iter().flatten().all(fits) && rows.iter().any(|r| r.len() > 1)).then_some(rows)
    }
}

/// Tables with every second row shaded look like separate boxes. Joins them, together with
/// the rows in between.
fn join_bands(frames: Vec<Frame>, chars: &[Char]) -> Vec<Frame> {
    const NEAR: f32 = 90.0;
    /// Adds a line between the rows of text in an unshaded band.
    fn split(f: &mut Frame, rows: Vec<Vec<Seg>>, bottom: f32, shaded: f32) {
        let end = f.ys.len() - 1;
        // A band about as high as the shaded row before it is one row with wrapped text.
        if bottom - f.ys[end] < shaded.max(f.ys[end] - f.ys[end - 1]) * 1.6 {
            return;
        }
        let cols: Vec<(f32, f32)> = f.xs.windows(2).map(|w| (w[0], w[1])).collect();
        let (x0, x1) = (f.xs[0], f.xs[f.xs.len() - 1]);
        let rows: Vec<Vec<Seg>> = rows.into_iter().filter(|r| !r.is_empty()).collect();
        // One full row per line of text means that nothing is wrapped.
        let full = rows.iter().filter(|r| r.len() * 10 >= cols.len() * 7).count() * 10 >= rows.len() * 8;
        let rows = if full { rows } else { join_wrapped(rows, &cols) };
        for r in rows.iter().skip(1) {
            let top = r.iter().map(|s| s.y - s.size).fold(f32::MAX, f32::min);
            if full && top < bottom {
                f.ys.push(top);
                f.hs.push(Rule { at: top, from: x0, to: x1 });
            }
        }
    }
    let mut out: Vec<(Frame, bool)> = Vec::new();
    for f in frames {
        if let Some((p, joined)) = out.last_mut() {
            let same = p.xs.len() == f.xs.len() && p.xs.iter().zip(&f.xs).all(|(a, b)| (a - b).abs() <= SNAP);
            let (top, bottom) = (p.ys[p.ys.len() - 1], f.ys[0]);
            let between = if same && bottom - top < NEAR * 4.0 { p.rows_between(chars, top, bottom) } else { None };
            if let Some(rows) = between.filter(|r| bottom - top < NEAR || r.iter().all(|r| r.len() * 2 >= p.xs.len())) {
                split(p, rows, bottom, f.ys[1] - f.ys[0]);
                p.vs.extend(f.xs.iter().map(|x| Rule { at: *x, from: top, to: bottom }));
                p.ys.extend(f.ys);
                p.hs.extend(f.hs);
                p.vs.extend(f.vs);
                *joined = true;
                continue;
            }
        }
        out.push((f, false));
    }
    out.into_iter()
        .filter_map(|(mut f, joined)| {
            let end = f.ys[f.ys.len() - 1];
            // The header can sit above the first line or shaded row.
            let start = f.ys[0];
            let cols = f.xs.len() - 1;
            let header = f.rows_between(chars, start - 20.0, start).filter(|r| r.len() == 1 && cols > 2 && r[0].len() + 1 >= cols);
            if let Some(r) = header.filter(|_| joined || f.ys.len() > 2) {
                let top = r[0][0].y - r[0][0].size;
                f.vs.extend(f.xs.iter().map(|x| Rule { at: *x, from: top, to: start }));
                f.ys.insert(0, top);
                f.hs.push(Rule { at: start, from: f.xs[0], to: f.xs[cols] });
            }
            if !joined && f.ys.len() > 2 {
                return Some(f);
            }
            let below = f.rows_between(chars, end, end + 40.0).filter(|r| r[0].len() > 1);
            if !joined {
                // Only the header is drawn: the rows below are found by their alignment.
                return below.is_none().then_some(f);
            }
            // The last row can be an unshaded one.
            if let Some(rows) = below {
                let near = 1 + rows.windows(2).take_while(|w| w[1][0].y - w[0][0].y <= w[1][0].size * 1.7).count();
                let rows: Vec<Vec<Seg>> = rows.into_iter().take(near).collect();
                let bottom = rows[near - 1][0].y + rows[0][0].size * 0.4;
                split(&mut f, rows, bottom, 0.0);
                f.vs.extend(f.xs.iter().map(|x| Rule { at: *x, from: end, to: bottom }));
                f.ys.push(bottom);
            }
            Some(f)
        })
        .collect()
}

/// Removes the rows or columns of a grid that hold no text: double lines, borders and spacing.
fn drop_empty(lines: &mut Vec<f32>, rules: &mut [Rule], text: impl Iterator<Item = f32>) {
    let mut used = vec![false; lines.len()];
    text.for_each(|t| used[lines.partition_point(|l| *l <= t).max(1) - 1] = true);
    for i in (0..lines.len() - 1).rev().filter(|&i| !used[i]) {
        let (from, to) = (lines[i], lines[i + 1]);
        // What separated the neighbours still does.
        rules.iter_mut().filter(|r| (r.at - from).abs() <= SNAP).for_each(|r| r.at = to);
        lines.remove(i);
    }
}

/// Fills the cells of a grid. Gives up, returning the characters, when it is not really a table.
fn grid(xs: &[f32], ys: &[f32], hs: &[Rule], vs: &[Rule], rest: &mut Vec<Char>, drawn: bool) -> Option<Table> {
    let (mut xs, mut ys, mut hs, mut vs) = (xs.to_vec(), ys.to_vec(), hs.to_vec(), vs.to_vec());
    let bounds = [xs[0], ys[0], xs[xs.len() - 1], ys[ys.len() - 1]];
    let middle = |c: &Char| ((c.x0 + c.x1) / 2.0, c.y - c.size * 0.3);
    let within = |c: &Char| {
        let (x, y) = middle(c);
        x > bounds[0] && x < bounds[2] && y > bounds[1] && y < bounds[3]
    };
    let inked: Vec<(f32, f32)> = rest.iter().filter(|c| c.c != ' ' && within(c)).map(middle).collect();
    drop_empty(&mut xs, &mut vs, inked.iter().map(|p| p.0));
    drop_empty(&mut ys, &mut hs, inked.iter().map(|p| p.1));
    if xs.len() < 2 || ys.len() < 2 {
        return None;
    }
    let (cols, rows) = (xs.len() - 1, ys.len() - 1);
    let covers = |r: &Rule, from: f32, to: f32| r.to.min(to) - r.from.max(from) >= (to - from) * 0.6;
    let wall_right = |r: usize, c: usize| c + 1 == cols || vs.iter().any(|v| (v.at - xs[c + 1]).abs() <= SNAP && covers(v, ys[r], ys[r + 1]));
    let wall_below = |r: usize, c: usize| r + 1 == rows || hs.iter().any(|h| (h.at - ys[r + 1]).abs() <= SNAP && covers(h, xs[c], xs[c + 1]));

    let mut owner = vec![vec![None; cols]; rows];
    let mut cells: Vec<Vec<RawCell>> = Vec::with_capacity(rows);
    for r in 0..rows {
        cells.push(Vec::new());
        for c in 0..cols {
            if owner[r][c].is_some() {
                continue;
            }
            let mut c2 = c;
            while !wall_right(r, c2) && owner[r][c2 + 1].is_none() {
                c2 += 1;
            }
            let mut r2 = r;
            while r2 + 1 < rows
                && (c..=c2).all(|k| !wall_below(r2, k) && owner[r2 + 1][k].is_none())
                && (c..c2).all(|k| !wall_right(r2 + 1, k))
                && wall_right(r2 + 1, c2)
            {
                r2 += 1;
            }
            let id = (r, cells[r].len());
            for line in owner.iter_mut().take(r2 + 1).skip(r) {
                line[c..=c2].fill(Some(id));
            }
            cells[r].push(RawCell { chars: Vec::new(), colspan: (c2 - c + 1) as u32, rowspan: (r2 - r + 1) as u32 });
        }
    }
    let (inside, outside): (Vec<Char>, Vec<Char>) = rest.drain(..).partition(within);
    for c in &inside {
        let (x, y) = ((c.x0 + c.x1) / 2.0, c.y - c.size * 0.3);
        let col = xs.partition_point(|v| *v <= x).clamp(1, cols) - 1;
        let row = ys.partition_point(|v| *v <= y).clamp(1, rows) - 1;
        if let Some((r, i)) = owner[row][col] {
            cells[r][i].chars.push(*c);
        }
    }
    let total = cells.iter().flatten().count();
    let filled = cells.iter().flatten().filter(|c| c.chars.iter().any(|c| c.c != ' ')).count();
    // Charts and decorative boxes also have crossing lines, but hardly any text per cell.
    let mono = inside.iter().all(|c| c.mono || c.c == ' ');
    let long = |c: &RawCell| c.chars.len() > 250;
    let list = cols > 1 || filled >= 4 && filled * 3 >= total * 2 && !mono && !cells.iter().flatten().any(long);
    let real = list && filled >= 3 && (filled * 2 >= total || drawn && (filled * 4 >= total || filled >= 12 && filled * 8 >= total));
    *rest = outside;
    if !real {
        rest.extend(inside);
        return None;
    }
    if cells.len() < 2 && cells.iter().flatten().count() < 2 {
        rest.extend(inside);
        return None;
    }
    Some(Table { bounds, rows: cells })
}

/// Tables that only have horizontal lines, as in most scientific papers.
fn between_rules(rules: Vec<Rule>, rest: &mut Vec<Char>) -> Vec<Table> {
    let mut out = Vec::new();
    let mut used = vec![false; rules.len()];
    for i in 0..rules.len() {
        if used[i] {
            continue;
        }
        let same: Vec<usize> = (i..rules.len())
            .filter(|&j| !used[j] && (rules[j].from - rules[i].from).abs() < 5.0 && (rules[j].to - rules[i].to).abs() < 5.0)
            .collect();
        let width = rules[i].to - rules[i].from;
        if same.len() < 3 || width < 40.0 {
            continue;
        }
        // Tables of the same width can follow each other. A long line of text, such as a
        // caption, ends the first one.
        let prose = |a: f32, b: f32| {
            let band = rest.iter().filter(|c| c.y - c.size * 0.3 > a && c.y - c.size * 0.3 < b && c.x1 > rules[i].from && c.x0 < rules[i].to);
            let rows = rows_of(segments(band.copied().collect()));
            rows.iter().filter(|r| r.len() == 1 && r[0].x1 - r[0].x0 > width * 0.8 && r[0].text_len() > 40).count() >= 2
        };
        let end = 1 + same.windows(2).take_while(|w| !prose(rules[w[0]].at, rules[w[1]].at)).count();
        let same = &same[..end];
        if same.len() < 3 {
            continue;
        }
        // Underlined page titles share the same width, so take only lines with a table between them.
        let ys: Vec<f32> = same.iter().map(|&j| rules[j].at).collect();
        let (top, bottom) = (ys[0], ys[ys.len() - 1]);
        let (x0, x1) = (rules[i].from - 2.0, rules[i].to + 2.0);
        let (inside, outside): (Vec<Char>, Vec<Char>) = rest.drain(..).partition(|c| {
            let y = c.y - c.size * 0.3;
            c.x0 >= x0 && c.x1 <= x1 + c.size && y > top && y < bottom
        });
        *rest = outside;
        let mut rows = rows_of(segments(inside.clone()));
        let mut cols = columns(&rows, true);
        if cols.is_none() && ys.len() == 3 {
            // Narrow columns leave small gaps. The header shows them best.
            let tight = rows_of(segments_at(inside.clone(), 0.45));
            let fits = |cols: &[(f32, f32)]| tight.iter().flatten().all(|s| cols.iter().filter(|c| c.0 < s.x1 && s.x0 < c.1).count() == 1);
            if tight.len() >= 3 && tight[0].len() > 1 && tight[1][0].y > ys[1] && tight[1..].iter().all(|r| r.len() <= tight[0].len()) {
                cols = columns(&tight[..1], true).filter(|c| fits(c));
                rows = tight;
            }
        }
        let Some(cols) = cols else {
            rest.extend(inside);
            continue;
        };
        // The first line is often under the header, and the last one above the final row.
        for (edge, above) in [(top, true), (bottom, false)] {
            let near = |c: &Char| {
                let gap = if above { edge - c.y } else { c.y - c.size - edge };
                c.x0 >= x0 && c.x1 <= x1 + c.size && gap > -c.size * 0.3 && gap < c.size
            };
            let row = segments(rest.iter().filter(|c| near(c)).copied().collect());
            let mut hit: Vec<usize> = row.iter().filter_map(|s| cols.iter().position(|c| c.0 < s.x1 && s.x0 < c.1)).collect();
            hit.dedup();
            if row.len() >= 2 && hit.len() == row.len() && rows_of(row.clone()).len() == 1 {
                rest.retain(|c| !near(c));
                if above { rows.insert(0, row) } else { rows.push(row) }
            }
        }
        // With a line under every row, text wrapped inside a cell can be put back together.
        if ys.len() >= 4 && rows.len() + 1 >= ys.len() {
            let mut banded: Vec<Vec<Seg>> = vec![Vec::new(); ys.len() + 1];
            for s in rows.into_iter().flatten() {
                banded[ys.partition_point(|y| *y < s.y - s.size * 0.3)].push(s);
            }
            banded.retain(|b| !b.is_empty());
            rows = banded;
        } else {
            rows = join_wrapped(rows, &cols);
        }
        if rows.len() < 2 {
            rest.extend(rows.into_iter().flatten().flat_map(|s| s.chars));
            continue;
        }
        same.iter().for_each(|&j| used[j] = true);
        out.push(build(rows, &cols));
    }
    out
}

/// Groups segments that share a baseline.
fn rows_of(mut segs: Vec<Seg>) -> Vec<Vec<Seg>> {
    segs.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut rows: Vec<Vec<Seg>> = Vec::new();
    for s in segs {
        match rows.last_mut() {
            Some(r) if s.y - r[0].y <= s.size.min(r[0].size) * 0.45 => r.push(s),
            _ => rows.push(vec![s]),
        }
    }
    for r in &mut rows {
        r.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    }
    rows
}

/// Finds column ranges shared by the rows, or `None` when the text does not line up.
fn columns(rows: &[Vec<Seg>], has_rules: bool) -> Option<Vec<(f32, f32)>> {
    let widest = rows.iter().map(Vec::len).max().unwrap_or(0);
    if widest < 2 {
        return None;
    }
    // Start from the rows with most cells; shorter rows often have merged headers.
    let mut cols: Vec<(f32, f32)> = Vec::new();
    let full: Vec<&Vec<Seg>> = rows.iter().filter(|r| r.len() * 10 >= widest * 7 && r.len() >= 2).collect();
    for s in full.iter().flat_map(|r| r.iter()) {
        let mut range = (s.x0, s.x1);
        cols.retain(|c| {
            let meets = c.0 < range.1 && range.0 < c.1;
            if meets {
                range = (range.0.min(c.0), range.1.max(c.1));
            }
            !meets
        });
        cols.push(range);
    }
    cols.sort_by(|a, b| a.0.total_cmp(&b.0));
    if cols.len() < 2 || (cols.len() * 10 < widest * 6) {
        return None;
    }
    if has_rules {
        return Some(cols);
    }
    // Without lines, be strict: prose in columns must not turn into a table.
    let cells: Vec<usize> = rows.iter().flatten().map(Seg::text_len).collect();
    let mean = cells.iter().sum::<usize>() as f32 / cells.len().max(1) as f32;
    let several = rows.iter().filter(|r| r.len() > 1).count();
    let enough =
        full.len() >= 3 && full.len() * 10 >= rows.len() * 6 || cols.len() > 2 && full.len() >= 2 && rows.len() >= 4 && several * 2 >= rows.len();
    let short = mean <= if cols.len() == 2 { 26.0 } else { 32.0 };
    let aligned = cols.iter().filter(|c| {
        let near =
            |edge: fn(&Seg) -> f32, at: f32| full.iter().filter(|r| r.iter().any(|s| s.x0 < c.1 && s.x1 > c.0 && (edge(s) - at).abs() < 2.5)).count();
        let mid = (c.0 + c.1) / 2.0;
        near(|s| s.x0, c.0).max(near(|s| s.x1, c.1)).max(near(|s| (s.x0 + s.x1) / 2.0, mid)) * 10 >= full.len() * 6
    });
    // A column of numbers next to prose is a list of notes, not a table.
    let wordy = cols.iter().any(|c| {
        let own: Vec<usize> = rows.iter().flatten().filter(|s| s.x0 < c.1 && s.x1 > c.0).map(Seg::text_len).collect();
        own.iter().sum::<usize>() > own.len() * 40
    });
    (enough && short && !wordy && aligned.count() == cols.len()).then_some(cols)
}

/// Puts lines wrapped inside cells back into one row, when lines within a row sit closer
/// together than the rows themselves.
fn join_wrapped(rows: Vec<Vec<Seg>>, cols: &[(f32, f32)]) -> Vec<Vec<Seg>> {
    let step = |i: usize| rows[i][0].y - rows[i - 1][0].y;
    let mut steps: Vec<f32> = (1..rows.len()).map(step).collect();
    steps.sort_by(f32::total_cmp);
    // Rows can also be grouped by spacing. Wrapped text looks different: it is made of words,
    // and each line is so full that the next word did not fit.
    let is_wrapped = |split: f32| {
        let (mut wrapped, mut other) = (0, 0);
        for i in (1..rows.len()).filter(|&i| step(i) < split) {
            for s in &rows[i] {
                let Some(col) = cols.iter().find(|c| c.0 < s.x1 && s.x0 < c.1) else { continue };
                // Cells centred vertically start on different lines, so look further up in the same row.
                let first = (0..=i).rev().find(|&j| j == 0 || step(j) >= split).unwrap_or(0);
                let above = rows[first..i].iter().rev().flatten().find(|a| a.x0 < col.1 && a.x1 > col.0);
                let Some(above) = above else { continue };
                let letters = s.chars.iter().filter(|c| c.c.is_alphabetic()).count() * 2 > s.text_len();
                let word = s.chars.iter().take_while(|c| c.c != ' ').last().map_or(0.0, |c| c.x1 - s.x0);
                let full = above.x1 - above.x0 + word + s.size * 0.2 > (col.1 - col.0) * 0.93;
                if letters && full { wrapped += 1 } else { other += 1 }
            }
        }
        wrapped >= 2 && wrapped >= other * 5
    };
    let gaps = steps.windows(2).rev().filter(|w| w[1] > w[0].max(0.1) * 1.12).map(|w| (w[0] + w[1]) / 2.0);
    let Some(split) = gaps.take(20).find(|s| is_wrapped(*s)) else {
        return rows;
    };
    let joins: Vec<bool> = (0..rows.len()).map(|i| i > 0 && step(i) < split).collect();
    let mut out: Vec<Vec<Seg>> = Vec::new();
    for (row, join) in rows.into_iter().zip(joins) {
        match out.last_mut() {
            Some(p) if join => p.extend(row),
            _ => out.push(row),
        }
    }
    out
}

fn build(rows: Vec<Vec<Seg>>, cols: &[(f32, f32)]) -> Table {
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut out: Vec<Vec<RawCell>> = Vec::new();
    for row in rows {
        let mut line: Vec<RawCell> = Vec::new();
        let mut cells: Vec<Vec<Char>> = vec![Vec::new(); cols.len()];
        let mut spans = vec![1u32; cols.len()];
        for s in row {
            bounds = [bounds[0].min(s.x0), bounds[1].min(s.y - s.size), bounds[2].max(s.x1), bounds[3].max(s.y + s.size * 0.25)];
            let hit: Vec<usize> = (0..cols.len()).filter(|&i| cols[i].0 < s.x1 && s.x0 < cols[i].1).collect();
            let first = hit.first().copied().unwrap_or_else(|| {
                let mid = (s.x0 + s.x1) / 2.0;
                let dist = |i: usize| ((cols[i].0 + cols[i].1) / 2.0 - mid).abs();
                (0..cols.len()).min_by(|a, b| dist(*a).total_cmp(&dist(*b))).unwrap_or(0)
            });
            spans[first] = spans[first].max(hit.len().max(1) as u32);
            cells[first].extend(s.chars);
        }
        let mut i = 0;
        while i < cols.len() {
            // A merged cell only covers columns that are empty in this row.
            let free = cells[i + 1..].iter().take_while(|c| c.is_empty()).count() as u32;
            let colspan = spans[i].min(free + 1);
            line.push(RawCell { chars: std::mem::take(&mut cells[i]), colspan, rowspan: 1 });
            i += colspan as usize;
        }
        out.push(line);
    }
    Table { bounds, rows: out }
}

/// Finds tables without lines by looking for rows whose pieces line up.
pub fn aligned(segs: Vec<Seg>, page: &RawPage) -> (Vec<Table>, Vec<Seg>) {
    let rows = rows_of(segs);
    let mut tables = Vec::new();
    let mut rest: Vec<Seg> = Vec::new();
    let mut run: Vec<Vec<Seg>> = Vec::new();
    let mut close = |run: &mut Vec<Vec<Seg>>, rest: &mut Vec<Seg>| {
        let mut rows = std::mem::take(run);
        let mut tail: Vec<Vec<Seg>> = Vec::new();
        let steps = rows.windows(2).map(|w| w[1][0].y - w[0][0].y);
        let tight = steps.fold(f32::MAX, f32::min) * 1.12;
        while rows.last().is_some_and(|r| r.len() < 2) {
            // The last line of a wrapped cell is as close as the wrapped lines before it.
            let n = rows.len();
            if n > 2 && (2..n).rev().take_while(|&i| rows[i].len() < 2).all(|i| rows[i][0].y - rows[i - 1][0].y < tight) {
                break;
            }
            tail.extend(rows.pop());
        }
        let only_markers = rows.iter().all(|r| r.len() < 2 || r.len() == 2 && is_marker(&r[0]));
        match columns(&rows, false).filter(|_| !only_markers) {
            Some(cols) => {
                let first = cols[0];
                let mut merged: Vec<Vec<Seg>> = Vec::new();
                for r in rows {
                    // A row that starts empty and sits close below continues the one above.
                    let wrapped = r.len() < cols.len()
                        && r[0].x0 > first.1
                        && merged
                            .last()
                            .and_then(|p: &Vec<Seg>| p.iter().map(|s| s.y).reduce(f32::max))
                            .is_some_and(|y| r[0].y - y < r[0].size * 1.35);
                    match merged.last_mut() {
                        Some(p) if wrapped => p.extend(r),
                        _ => merged.push(r),
                    }
                }
                tables.push(build(join_wrapped(merged, &cols), &cols));
            }
            None => rest.extend(rows.into_iter().flatten()),
        }
        rest.extend(tail.into_iter().flatten());
    };
    let mut last_y = f32::MIN;
    for row in rows {
        let size = row[0].size;
        let far = row[0].y - last_y > size * 3.0;
        // One full-width line of prose ends a table.
        let prose = row.len() == 1 && {
            let s = &row[0];
            let in_column = run
                .iter()
                .rev()
                .filter(|r| r.len() > 1)
                .take(3)
                .flatten()
                .any(|c| ((c.x0 - s.x0).abs() < 2.5 || (c.x1 - s.x1).abs() < 2.5) && (c.size - s.size).abs() < 0.3);
            s.x1 - s.x0 > page.width * 0.45 || !in_column && run.last().is_some_and(|r| r.len() == 1)
        };
        if far || prose {
            close(&mut run, &mut rest);
        }
        last_y = row[0].y;
        if row.len() >= 2 || !run.is_empty() {
            run.push(row);
        } else {
            rest.extend(row);
        }
    }
    close(&mut run, &mut rest);
    (tables, rest)
}

/// Bullets and item numbers form their own column but are not table cells.
fn is_marker(s: &Seg) -> bool {
    let text: String = s.chars.iter().map(|c| c.c).filter(|c| *c != ' ').collect();
    super::assemble::list_marker(&format!("{text} x")).is_some()
}
