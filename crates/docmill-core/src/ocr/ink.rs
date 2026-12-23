//! What the pixels say beyond the letters: font size, boldness and ruling lines.

use super::image::Image;
use crate::pdf::extract::Rule;

/// The part of a line between the feet and the tops of most letters, in pixels.
#[derive(Debug, Clone, Copy, Default)]
pub struct Band {
    pub top: f32,
    pub bottom: f32,
    /// Usual thickness of the strokes.
    pub stroke: f32,
}

impl Band {
    /// Looks around the middle of an image that is taller than the line itself.
    /// `height` is the expected height of the line.
    pub fn find(image: &Image, height: f32) -> Option<Self> {
        let (w, h) = (image.width, image.height);
        let gray = image.gray();
        let middle = h as f32 / 2.0;
        let near = |part: f32| ((middle - height * part).max(0.0) as usize)..((middle + height * part).ceil() as usize).min(h);
        let mut sorted: Vec<u8> = near(0.4).flat_map(|y| &gray[y * w..(y + 1) * w]).copied().collect();
        sorted.sort_unstable();
        let at = |part: f32| sorted.get(((sorted.len().max(1) - 1) as f32 * part) as usize).map_or(0.0, |g| *g as f32);
        // Ink is the side further away from the usual brightness.
        let (low, paper, high) = (at(0.02), at(0.6), at(0.98));
        let ink = if high - paper > paper - low { high } else { low };
        if (ink - paper).abs() < 20.0 {
            return None;
        }
        // Faint spots are noise.
        let cover = |i: usize| Some((gray[i] as f32 - paper) / (ink - paper)).filter(|c| *c > 0.25).map_or(0.0, |c| c.min(1.0));
        let rows: Vec<f32> = (0..h).map(|y| (0..w).map(|x| cover(y * w + x)).sum()).collect();
        let core = near(0.2);
        let level = rows[core.clone()].iter().sum::<f32>() / core.len().max(1) as f32 * 0.5;
        let start = core.max_by(|a, b| rows[*a].total_cmp(&rows[*b]))?;
        if level < 0.5 {
            return None;
        }
        // The edges lie between two rows of pixels.
        let part = |inside: usize, outside: usize| (rows[inside] - level) / (rows[inside] - rows[outside]).max(0.01);
        let top = (0..start).rev().find(|y| rows[*y] < level).map_or(0.0, |y| y as f32 + 1.0 - part(y + 1, y).clamp(0.0, 1.0) + 0.5);
        let bottom = (start..h).find(|y| rows[*y] < level).map_or(h as f32, |y| y as f32 + part(y - 1, y).clamp(0.0, 1.0) - 0.5);
        let (mut area, mut runs) = (0.0, 0.0f32);
        for y in top as usize..(bottom as usize).min(h) {
            let mut inside = false;
            for x in 0..w {
                let c = cover(y * w + x);
                area += c;
                if (c > 0.5) != inside {
                    inside = !inside;
                    runs += if inside { 1.0 } else { 0.0 };
                }
            }
        }
        Some(Self { top, bottom, stroke: area / runs.max(1.0) }).filter(|b| b.bottom - b.top >= 2.0)
    }

    /// Font size, from what the band shows: small letters, or capitals and digits.
    pub fn size(&self, text: impl Iterator<Item = char>) -> f32 {
        let (mut small, mut tall) = (0, 0);
        text.filter(|c| c.is_alphanumeric()).for_each(|c| if c.is_lowercase() { small += 1 } else { tall += 1 });
        (self.bottom - self.top) / if small >= tall { 0.48 } else { 0.7 }
    }
}

/// The middle value when each counts as often as its weight.
pub fn median(mut values: Vec<(f32, usize)>) -> f32 {
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = values.iter().map(|v| v.1).sum::<usize>() / 2;
    let mut sum = 0;
    values
        .iter()
        .find(|v| {
            sum += v.1;
            sum > half
        })
        .map_or(0.0, |v| v.0)
}

/// What was measured of one line, in pixels.
#[derive(Debug, Clone, Copy, Default)]
pub struct Measured {
    pub size: f32,
    /// Thickness of the strokes compared to the font size.
    pub stroke: f32,
    pub letters: usize,
    /// Numbers and formulas have no small letters to measure, so their size is a guess.
    pub wordy: bool,
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
}

/// Which lines have thicker strokes than others of about the same size.
pub fn heavy(lines: &[Measured]) -> Vec<bool> {
    let usual = |like: &dyn Fn(&Measured) -> bool| {
        let same: Vec<_> = lines.iter().filter(|l| l.wordy && like(l)).map(|l| (l.stroke, l.letters)).collect();
        (same.iter().map(|s| s.1).sum::<usize>(), median(same))
    };
    let (_, page) = usual(&|_| true);
    lines
        .iter()
        .map(|l| {
            // Small print looks thicker because of blur.
            let (letters, near) = usual(&|o| (0.75..1.33).contains(&(o.size / l.size)));
            let normal = if letters > 200 { near } else { page };
            l.wordy && normal > 0.0 && l.stroke > normal * 1.27
        })
        .collect()
}

/// Measured sizes vary a little from line to line. Gives lines close to the usual size exactly
/// that size, and larger or smaller ones one of a few steps.
pub fn snap_sizes(lines: &[Measured]) -> Vec<f32> {
    let body = median(lines.iter().filter(|l| l.wordy).map(|l| (l.size, l.letters)).collect());
    let body = if body > 0.0 { body } else { median(lines.iter().map(|l| (l.size, 1)).collect()) }.max(1.0);
    let heavy = heavy(lines);
    let smooth = |i: usize| {
        let l = &lines[i];
        if !l.wordy {
            return if (0.6..1.6).contains(&(l.size / body)) { body } else { l.size };
        }
        if heavy[i] || !(0.7..1.45).contains(&(l.size / body)) {
            return l.size;
        }
        // Lines of one paragraph have the same size.
        let part = |o: &Measured| {
            let shared = l.x1.min(o.x1) - l.x0.max(o.x0);
            let close = (o.y - l.y).abs() < l.size.max(o.size) * 3.2;
            close && shared > (l.x1 - l.x0).max(o.x1 - o.x0) * 0.6 && (0.7..1.45).contains(&(o.size / l.size))
        };
        median((0..lines.len()).filter(|j| *j == i || !heavy[*j] && lines[*j].wordy && part(&lines[*j])).map(|j| (lines[j].size, 1)).collect())
    };
    let snap = |s: f32| {
        let r = s / body;
        if (0.8..1.2).contains(&r) { body } else { body * ((r.ln() / 0.18).round() * 0.18).exp() }
    };
    (0..lines.len()).map(|i| snap(smooth(i))).collect()
}

/// Gives the pieces of one row exactly the same baseline. Each piece is its baseline, size, start and end.
pub fn snap_rows(pieces: &[(f32, f32, f32, f32)]) -> Vec<f32> {
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by(|a, b| pieces[*a].0.total_cmp(&pieces[*b].0));
    let mut out = vec![0.0; pieces.len()];
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let (y, size, from, to) = pieces[i];
        let fits = |row: &&mut Vec<usize>| {
            let near = (y - pieces[row[0]].0).abs() < size.min(pieces[row[0]].1) * 0.4;
            near && row.iter().all(|j| pieces[*j].3 <= from + size * 0.3 || pieces[*j].2 >= to - size * 0.3)
        };
        match rows.iter_mut().rev().take(12).find(fits) {
            Some(row) => row.push(i),
            None => rows.push(vec![i]),
        }
    }
    for row in rows {
        let y = median(row.iter().map(|i| (pieces[*i].0, 1)).collect());
        row.into_iter().for_each(|i| out[i] = y);
    }
    out
}

/// Finds the lines of tables, in points: thin dark or light strokes, and the edges of shaded areas.
/// `boxes` are the lines of text as middle, width and height in pixels. The last part of the result
/// has the heights of real strokes.
pub fn rules(image: &Image, boxes: &[((f32, f32), f32, f32)], scale: f32) -> (Vec<Rule>, Vec<Rule>, Vec<f32>) {
    let (w, h) = (image.width, image.height);
    let gray = image.gray();
    let turned: Vec<u8> = (0..w * h).map(|i| gray[(i % h) * w + i / h]).collect();
    let rule = |(at, from, to, _): Straight| Rule { at: at / scale, from: from / scale, to: to / scale };
    // Rows of letters and the edges of paragraphs look like lines too. A real one is mostly clear of text.
    let row = |(y, from, to, _): &Straight| {
        let hit = |((cx, cy), bw, bh): &((f32, f32), f32, f32)| {
            if (y - cy).abs() < bh * 0.32 { (to.min(cx + bw / 2.0) - from.max(cx - bw / 2.0)).max(0.0) } else { 0.0 }
        };
        boxes.iter().map(hit).sum::<f32>() < (to - from) * 0.6
    };
    let column = |(x, from, to, _): &Straight| {
        let hit = |((cx, cy), bw, bh): &((f32, f32), f32, f32)| {
            if (x - cx).abs() < bw / 2.0 - bh * 0.1 { (to.min(cy + bh / 2.0) - from.max(cy - bh / 2.0)).max(0.0) } else { 0.0 }
        };
        boxes.iter().map(hit).sum::<f32>() < (to - from) * 0.4
    };
    let across: Vec<Straight> = straight_lines(&gray, w, h, 30.0 * scale).into_iter().filter(row).collect();
    let drawn = across.iter().filter(|l| l.3).map(|l| l.0 / scale).collect();
    let down = straight_lines(&turned, h, w, 12.0 * scale).into_iter().filter(column);
    (across.into_iter().map(rule).collect(), down.map(rule).collect(), drawn)
}

/// Position, start, end, and whether it is a stroke rather than the edge of an area.
type Straight = (f32, f32, f32, bool);

/// Finds horizontal lines. A line is a place where the brightness differs
/// from both sides, or changes between two even areas.
fn straight_lines(gray: &[u8], w: usize, h: usize, shortest: f32) -> Vec<Straight> {
    /// Distance to the pixels that are compared.
    const STEP: usize = 4;
    /// Pixels averaged along the line, against noise.
    const BLUR: usize = 15;
    const CHANGE: i32 = 10 * BLUR as i32;
    if w <= BLUR || h <= STEP * 4 {
        return Vec::new();
    }
    let mut soft = vec![0i32; w * h];
    for y in 0..h {
        let row = &gray[y * w..(y + 1) * w];
        let mut sum: i32 = row[..BLUR].iter().map(|g| *g as i32).sum();
        for x in 0..w {
            let start = x.saturating_sub(BLUR / 2);
            if x > BLUR / 2 && start + BLUR <= w {
                sum += row[start + BLUR - 1] as i32 - row[start - 1] as i32;
            }
            soft[y * w + x] = sum;
        }
    }
    struct Open {
        top: usize,
        last: usize,
        from: usize,
        to: usize,
    }
    let mut open: Vec<Open> = Vec::new();
    let mut out = Vec::new();
    let at = |x: usize, y: usize, up: isize| soft[(y as isize + up * STEP as isize) as usize * w + x];
    let is_stroke = |x: usize, y: usize| {
        let (above, below) = (at(x, y, 0) - at(x, y, -1), at(x, y, 0) - at(x, y, 1));
        above.signum() == below.signum() && above.abs().min(below.abs()) > CHANGE
    };
    let mut close = |o: Open| {
        if o.last - o.top <= STEP * 5 {
            // A tilted line crosses several rows.
            let stroke = (o.from..o.to).filter(|x| (o.top..=o.last).any(|y| is_stroke(*x, y))).count() * 2 > o.to - o.from;
            out.push(((o.top + o.last + 1) as f32 / 2.0, o.from as f32, o.to as f32, stroke));
        }
    };
    for y in STEP * 2..h - STEP * 2 {
        let is_line = |x: usize| {
            let (above, below) = (at(x, y, -1), at(x, y, 1));
            let edge = (above - below).abs() > CHANGE && (above - at(x, y, -2)).abs() < CHANGE / 2 && (below - at(x, y, 2)).abs() < CHANGE / 2;
            edge || is_stroke(x, y)
        };
        let (mut start, mut end) = (None, 0);
        let mut runs = Vec::new();
        for x in 0..=w {
            if x < w && is_line(x) {
                start.get_or_insert(x);
                end = x + 1;
            } else if let Some(s) = start
                && (x == w || x - end >= 7)
            {
                if (end - s) as f32 >= shortest {
                    runs.push((s, end));
                }
                start = None;
            }
        }
        for (from, to) in runs {
            match open.iter_mut().find(|o| o.last + 2 >= y && o.from < to && o.to > from) {
                Some(o) => (o.last, o.from, o.to) = (y, o.from.min(from), o.to.max(to)),
                None => open.push(Open { top: y, last: y, from, to }),
            }
        }
        let (still, done): (Vec<Open>, Vec<Open>) = open.into_iter().partition(|o| o.last + 2 > y);
        open = still;
        done.into_iter().for_each(&mut close);
    }
    open.into_iter().for_each(&mut close);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_gaps_and_edges_are_lines() {
        let (w, h) = (300, 200);
        let mut gray = vec![250u8; w * h];
        for x in 20..280 {
            // A slightly tilted stroke, and a shaded area with a white gap.
            let y = 40 + x / 130;
            gray[y * w + x] = 60;
            gray[(y + 1) * w + x] = 60;
            (100..160).filter(|y| !(129..132).contains(y)).for_each(|y| gray[y * w + x] = 210);
        }
        let lines = straight_lines(&gray, w, h, 100.0);
        let found: Vec<i32> = lines.iter().map(|l| l.0 as i32).collect();
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found.iter().zip([42, 100, 130, 160]).all(|(a, b)| (a - b).abs() <= 1), "{found:?}");
        assert_eq!(lines.iter().map(|l| l.3).collect::<Vec<_>>(), [true, false, true, false]);
    }

    #[test]
    fn rows_share_a_baseline() {
        let y = snap_rows(&[(100.0, 10.0, 0.0, 50.0), (102.0, 10.0, 80.0, 90.0), (101.0, 10.0, 120.0, 150.0), (112.0, 10.0, 0.0, 50.0)]);
        assert_eq!(y, [101.0, 101.0, 101.0, 112.0]);
    }

    #[test]
    fn close_sizes_become_equal() {
        let line = |(i, size): (usize, f32)| Measured { size, stroke: 0.1, letters: 40, wordy: true, x0: 0.0, x1: 200.0, y: i as f32 * 100.0 };
        let sizes = snap_sizes(&[10.0, 10.9, 9.2, 10.1, 16.0, 16.4].into_iter().enumerate().map(line).collect::<Vec<_>>());
        assert!(sizes[..4].iter().all(|s| *s == sizes[0]), "{sizes:?}");
        assert!(sizes[4] == sizes[5] && sizes[4] > 13.0, "{sizes:?}");
    }
}
