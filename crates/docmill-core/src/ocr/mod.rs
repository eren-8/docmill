//! Reads the text of page images with two small PP-OCRv5 models: one finds lines, one reads them.
//!
//! The result has the same form as the text of a normal PDF page, so that columns, tables
//! and headings are found by the same rules.

mod image;
mod ink;

pub(crate) use image::Image;

use crate::Error;
use crate::pdf::extract::{Char, RawPage};
use rten::{Model, RunOptions, ThreadPool};
use rten_imageproc::{Point, min_area_rect};
use rten_tensor::{NdTensor, prelude::*};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Finds lines of text.
pub const DETECT_FILE: &str = "detect.onnx";
/// Reads one line of text.
pub const READ_FILE: &str = "read.onnx";
/// The characters the reading model knows, one per line, in its own order.
pub const LETTERS_FILE: &str = "letters.txt";
/// The characters of the English model.
pub const ENGLISH_LETTERS: &str = include_str!("letters.txt");

/// Longest side of the image the detection model sees. Larger ones split lines into words.
const DETECT_SIDE: f32 = 960.0;
const LINE_HEIGHT: usize = 48;
const MAX_LINES: usize = 3000;

/// Models for reading scanned pages. Loading takes a few hundredths of a second.
pub struct Ocr {
    detect: Model,
    read: Model,
    letters: Vec<String>,
}

impl std::fmt::Debug for Ocr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ocr({} letters)", self.letters.len())
    }
}

type Failure = Box<dyn std::error::Error + Send + Sync>;
type Vector = (f32, f32);

/// Threads for one page at a time.
pub(crate) struct Threads {
    all: RunOptions,
    /// Small models run faster when each line has one thread than when a line is split.
    each: Vec<RunOptions>,
}

impl Threads {
    pub fn new(count: usize) -> Self {
        let pool = |n| RunOptions::default().with_thread_pool(Some(Arc::new(ThreadPool::with_num_threads(n))));
        Self { all: pool(count.max(1)), each: (0..count.max(1)).map(|_| pool(1)).collect() }
    }
}

/// A line of text in the image, which can be tilted.
#[derive(Debug, Clone, Copy)]
struct Line {
    center: Vector,
    /// Reading direction, and the direction from the top of the letters to their feet.
    along: Vector,
    down: Vector,
    width: f32,
    height: f32,
    /// Much taller than wide, so the text probably runs up or down the page.
    upright: bool,
}

impl Line {
    fn at(&self, x: f32, y: f32) -> Vector {
        let (x, y) = (x - self.width / 2.0, y - self.height / 2.0);
        (self.center.0 + self.along.0 * x + self.down.0 * y, self.center.1 + self.along.1 * x + self.down.1 * y)
    }

    /// Finds the letters, measured from the top of the box.
    fn band(&self, image: &Image) -> Option<ink::Band> {
        let (w, h) = (self.width.ceil().max(1.0), (self.height * 1.6).ceil());
        let above = (h - self.height) / 2.0;
        let area = image.crop(w as usize, h as usize, |x, y| self.at(x, y - above));
        let mut b = ink::Band::find(&area, self.height)?;
        if w > h * 5.0 {
            // Only the start of a paragraph is often bold, so the thinner half counts.
            let half = |from: f32| {
                let part = image.crop(w as usize / 2, h as usize, |x, y| self.at(x + from, y - above));
                ink::Band::find(&part, self.height).map_or(b.stroke, |b| b.stroke)
            };
            b.stroke = half(0.0).min(half(w / 2.0));
        }
        Some(ink::Band { top: b.top - above, bottom: b.bottom - above, ..b })
    }

    /// Corrects boxes that are too thin for their letters.
    fn fitted(self, image: &Image, usual: f32) -> Self {
        let taller = Self { height: self.height.max(usual * 0.7), ..self };
        let Some(b) = taller.band(image) else { return taller };
        let letters = b.bottom - b.top;
        if letters * 1.8 < taller.height {
            return taller;
        }
        let center = taller.at(taller.width / 2.0, (b.top + b.bottom) / 2.0 - letters * 0.2);
        Self { center, height: letters * 2.3, ..taller }
    }

    fn flipped(self) -> Self {
        let turn = |v: Vector| (-v.0, -v.1);
        Self { along: turn(self.along), down: turn(self.down), ..self }
    }
}

#[derive(Default)]
struct Reading {
    /// Characters with their position along the line, from 0 to 1.
    chars: Vec<(char, f32)>,
    confidence: f32,
    size: f32,
    /// Height of the baseline in the line's box, in pixels.
    baseline: f32,
    /// Thickness of the strokes compared to the font size.
    stroke: f32,
}

impl Ocr {
    /// Loads `detect.onnx`, `read.onnx` and `letters.txt` from a folder.
    pub fn load(dir: &Path) -> Result<Self, Error> {
        let file = |name: &str| dir.join(name);
        let fail = |name: &str, e: &dyn std::fmt::Display| Error::Ocr(format!("cannot load {}: {e}", file(name).display()));
        let model = |name: &str| Model::load_file(file(name)).map_err(|e| fail(name, &e));
        let letters = std::fs::read_to_string(file(LETTERS_FILE)).map_err(|e| fail(LETTERS_FILE, &e))?;
        // One of the characters is a wide space, so lines are not trimmed.
        let letters = letters.trim_end_matches(['\r', '\n']).split('\n').map(|l| l.trim_end_matches('\r').to_string()).collect();
        Ok(Self { detect: model(DETECT_FILE)?, read: model(READ_FILE)?, letters })
    }

    /// Reads a page. `scale` is the number of pixels per point.
    pub(crate) fn page(&self, mut image: Image, scale: f32, threads: &Threads) -> Result<RawPage, Failure> {
        let mut lines = self.lines(&image, threads)?;
        // Scans are sometimes sideways or upside down.
        let long = |upright: bool| lines.iter().filter(|l| l.upright == upright).map(|l| l.width).sum::<f32>();
        if long(true) > long(false) * 2.0 {
            image = image.quarter_turn();
            lines = self.lines(&image, threads)?;
        }
        let (mut lines, mut readings) = self.read_all(&image, lines, threads)?;
        if self.is_upside_down(&image, &lines, &readings, threads)? {
            image = image.quarter_turn().quarter_turn();
            let found = self.lines(&image, threads)?;
            (lines, readings) = self.read_all(&image, found, threads)?;
        }

        let tilt = tilt(&lines);
        let (sin, cos) = (-tilt).sin_cos();
        let middle = (image.width as f32 / 2.0, image.height as f32 / 2.0);
        let straight = |p: Vector| {
            let (x, y) = (p.0 - middle.0, p.1 - middle.1);
            (middle.0 + x * cos - y * sin, middle.1 + x * sin + y * cos)
        };
        let found: Vec<(Line, &Reading)> = lines.iter().zip(&readings).filter(|(_, r)| !r.chars.is_empty()).map(|(l, r)| (*l, r)).collect();
        let measured: Vec<ink::Measured> = found
            .iter()
            .map(|(l, r)| {
                let (x, y) = straight(l.at(l.width / 2.0, r.baseline));
                let wordy = is_wordy(r.chars.iter().map(|c| c.0));
                ink::Measured { size: r.size, stroke: r.stroke, letters: r.chars.len(), wordy, x0: x - l.width / 2.0, x1: x + l.width / 2.0, y }
            })
            .collect();
        let (sizes, heavy) = (ink::snap_sizes(&measured), ink::heavy(&measured));

        let mut page = RawPage { width: image.width as f32 / scale, height: image.height as f32 / scale, ocr: true, ..RawPage::default() };
        let pieces: Vec<_> = measured.iter().zip(&sizes).map(|(m, size)| (m.y, *size, m.x0, m.x1)).collect();
        let baselines = ink::snap_rows(&pieces);
        for (i, (line, reading)) in found.iter().enumerate() {
            let (size, start, y) = (sizes[i], pieces[i].2, if line.upright { pieces[i].0 } else { baselines[i] });
            let bold = heavy[i];
            let place = |c: char, x0: f32, x1: f32| Char {
                c,
                x0: x0 / scale,
                x1: x1 / scale,
                y: y / scale,
                size: size / scale,
                bold,
                italic: false,
                mono: false,
                link: 0,
            };
            let mut chars = Vec::with_capacity(reading.chars.len());
            let x = |i: usize| start + reading.chars[i].1 * line.width;
            for (i, (c, _)) in reading.chars.iter().enumerate() {
                // The model gives the middle of each letter. Neighbours touch unless they are far apart.
                // Spaces have no width of their own, or the gap between two columns would disappear.
                let reach = |j: usize| {
                    let touching = *c != ' ' && reading.chars[j].0 != ' ';
                    Some((x(i) - x(j)).abs() / 2.0).filter(|d| touching && *d < size * 0.65).unwrap_or(size * 0.28)
                };
                let before = if i > 0 { reach(i - 1) } else { size * 0.28 };
                let after = if i + 1 < reading.chars.len() { reach(i + 1) } else { size * 0.28 };
                // Letters are sorted by position later, so their boxes must not overlap.
                let from = chars.last().map_or(f32::MIN, |p: &Char| p.x1 * scale);
                let x0 = (x(i) - before).max(from);
                chars.push(place(*c, x0, (x(i) + after).max(x0 + 0.1)));
            }
            if line.upright {
                page.sideways.push(chars);
            } else {
                page.chars.extend(chars);
            }
        }
        let boxes = found.iter().map(|(l, _)| (straight(l.center), l.width, l.height)).collect::<Vec<_>>();
        let level = if tilt.abs() > 0.0015 { image.rotated(tilt) } else { image };
        (page.h_rules, page.v_rules, page.drawn) = ink::rules(&level, &boxes, scale);
        Ok(page)
    }

    fn lines(&self, image: &Image, threads: &Threads) -> Result<Vec<Line>, Failure> {
        let (w, h) = (image.width as f32, image.height as f32);
        let shrink = (DETECT_SIDE / w.max(h)).min(1.0);
        let side = |v: f32| ((v * shrink / 32.0).round().max(1.0) * 32.0) as usize;
        let (tw, th) = (side(w), side(h));
        let small = image.resized(tw, th);
        let (mean, spread) = ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        // The model expects blue, green, red.
        let input = NdTensor::from_fn([1, 3, th, tw], |[_, c, y, x]| (small.rgb[(y * tw + x) * 3 + 2 - c] as f32 / 255.0 - mean[c]) / spread[c]);
        let output: NdTensor<f32, 4> = self.detect.run_one(input.view().into(), Some(threads.all.clone()))?.try_into()?;
        let map: Vec<f32> = output.iter().copied().collect();
        if map.len() != tw * th {
            return Err("the detection model has an unexpected output size".into());
        }
        Ok(boxes(&map, tw, th, (w / tw as f32, h / th as f32)))
    }

    /// Reads a few long lines the other way round, if the page made little sense.
    fn is_upside_down(&self, image: &Image, lines: &[Line], readings: &[Reading], threads: &Threads) -> Result<bool, Failure> {
        let mut sample: Vec<usize> = (0..lines.len()).filter(|i| !lines[*i].upright).collect();
        sample.sort_by(|a, b| lines[*b].width.total_cmp(&lines[*a].width));
        sample.truncate(6);
        let mean = |r: &mut dyn Iterator<Item = &Reading>| r.map(|r| r.confidence).sum::<f32>() / sample.len().max(1) as f32;
        let normal = mean(&mut sample.iter().map(|i| &readings[*i]));
        if sample.is_empty() || normal > 0.9 {
            return Ok(false);
        }
        let flipped = sample.iter().map(|i| lines[*i].flipped()).collect();
        Ok(mean(&mut self.read_all(image, flipped, threads)?.1.iter()) > normal + 0.1)
    }

    /// Reads all lines. Also returns the lines with corrected boxes.
    fn read_all(&self, image: &Image, lines: Vec<Line>, threads: &Threads) -> Result<(Vec<Line>, Vec<Reading>), Failure> {
        let usual = ink::median(lines.iter().map(|l| (l.height, l.width as usize)).collect());
        let lines: Vec<Line> = lines.into_iter().map(|l| l.fitted(image, usual)).collect();
        // Long lines first, so that no thread is left with one at the end.
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|a, b| (lines[*b].width / lines[*b].height).total_cmp(&(lines[*a].width / lines[*a].height)));
        let next = AtomicUsize::new(0);
        let work = |options: &RunOptions| -> Result<Vec<(usize, Reading)>, Failure> {
            let mut done = Vec::new();
            while let Some(&i) = order.get(next.fetch_add(1, Relaxed)) {
                done.push((i, self.read_line(image, &lines[i], options)?));
            }
            Ok(done)
        };
        let parts: Vec<Result<Vec<(usize, Reading)>, Failure>> = std::thread::scope(|s| {
            let handles: Vec<_> = threads.each.iter().map(|o| s.spawn(|| work(o))).collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("a reading thread failed".into()))).collect()
        });
        let mut out: Vec<Reading> = lines.iter().map(|_| Reading::default()).collect();
        for part in parts {
            for (i, r) in part? {
                out[i] = r;
            }
        }
        Ok((lines, out))
    }

    fn read_line(&self, image: &Image, line: &Line, options: &RunOptions) -> Result<Reading, Failure> {
        let band = line.band(image);
        let width = ((LINE_HEIGHT as f32 * line.width / line.height).ceil() as usize).clamp(16, 3200);
        let crop = image.crop(width, LINE_HEIGHT, |x, y| line.at(x * line.width / width as f32, y * line.height / LINE_HEIGHT as f32));
        let padded = width.next_multiple_of(32);
        let input =
            NdTensor::from_fn(
                [1, 3, LINE_HEIGHT, padded],
                |[_, c, y, x]| {
                    if x < width { crop.rgb[(y * width + x) * 3 + 2 - c] as f32 / 127.5 - 1.0 } else { 0.0 }
                },
            );
        let output: NdTensor<f32, 3> = self.read.run_one(input.view().into(), Some(options.clone()))?.try_into()?;
        let [_, steps, classes] = output.shape();
        // The first class means "no letter" and the last one is a space.
        if classes != self.letters.len() + 2 {
            return Err(format!("letters.txt has {} characters, but the reading model has {}", self.letters.len(), classes.saturating_sub(2)).into());
        }
        let mut chars: Vec<(char, f32)> = Vec::new();
        let (mut last, mut sum, mut count) = (0, 0.0, 0.0);
        for t in 0..steps {
            let row = output.slice((0, t));
            let (best, p) = row.iter().enumerate().fold((0, f32::MIN), |a, (i, p)| if *p > a.1 { (i, *p) } else { a });
            if best != 0 && best != last {
                let at = (t as f32 + 0.5) / steps as f32 * padded as f32 / width as f32;
                let text = self.letters.get(best - 1).map_or(" ", String::as_str);
                chars.extend(text.chars().map(|c| (if c.is_whitespace() { ' ' } else { c }, at.min(1.0))));
                (sum, count) = (sum + p, count + 1.0);
            }
            last = best;
        }
        let confidence = if count > 0.0 { sum / count } else { 0.0 };
        if confidence < 0.5 || chars.iter().all(|c| c.0 == ' ') {
            return Ok(Reading { confidence, ..Reading::default() });
        }
        let band = band.unwrap_or(ink::Band { top: line.height * 0.33, bottom: line.height * 0.7, stroke: 0.0 });
        let size = band.size(chars.iter().map(|c| c.0));
        Ok(Reading { chars, confidence, size, baseline: band.bottom, stroke: band.stroke / size })
    }
}

/// Mostly words, not numbers or a formula.
fn is_wordy(text: impl Iterator<Item = char>) -> bool {
    let text: String = text.collect();
    let solid = text.chars().filter(|c| !c.is_whitespace()).count();
    let words = text.split(|c: char| !c.is_alphabetic()).map(|w| w.chars().count()).filter(|n| *n >= 3).sum::<usize>();
    words * 2 > solid
}

/// The usual slope of long lines, in radians.
fn tilt(lines: &[Line]) -> f32 {
    let long = lines.iter().filter(|l| !l.upright && l.width > l.height * 5.0);
    ink::median(long.map(|l| (l.along.1.atan2(l.along.0), l.width as usize)).collect())
}

/// Turns the map of the detection model into boxes around lines, in pixels of the full image.
fn boxes(map: &[f32], w: usize, h: usize, grow: Vector) -> Vec<Line> {
    let mut seen = vec![false; map.len()];
    let mut out = Vec::new();
    for start in 0..map.len() {
        if seen[start] || map[start] <= 0.3 || out.len() >= MAX_LINES {
            continue;
        }
        seen[start] = true;
        let mut open = vec![start];
        let (mut outline, mut sum, mut area) = (Vec::new(), 0.0, 0.0);
        while let Some(i) = open.pop() {
            let (x, y) = (i % w, i / w);
            sum += map[i];
            area += 1.0;
            let mut edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let n = ny * w + nx;
                    if map[n] <= 0.3 {
                        edge = true;
                    } else if !seen[n] {
                        seen[n] = true;
                        open.push(n);
                    }
                }
            }
            if edge {
                outline.push(Point::from_yx(y as f32 + 0.5, x as f32 + 0.5));
            }
        }
        if area < 10.0 || sum / area < 0.6 {
            continue;
        }
        let Some(rect) = min_area_rect(&outline) else { continue };
        let c = rect.corners();
        let side = |a: usize, b: usize| (c[b].x - c[a].x, c[b].y - c[a].y);
        let (mut along, mut down) = (side(0, 1), side(1, 2));
        if along.0.abs() < down.0.abs() {
            std::mem::swap(&mut along, &mut down);
        }
        let length = |v: Vector| v.0.hypot(v.1);
        let (mut width, mut height) = (length(along) + 1.0, length(down) + 1.0);
        let l = length(along).copysign(along.0);
        let mut along = if l.abs() < 0.001 { (1.0, 0.0) } else { (along.0 / l, along.1 / l) };
        let mut down = (-along.1, along.0);
        // The model marks only the core of each line.
        let margin = width * height * 1.5 / (width + height);
        (width, height) = (width + margin, height + margin);
        let upright = height > width * 1.5;
        if upright {
            (along, down) = ((-down.0, -down.1), along);
            std::mem::swap(&mut width, &mut height);
        }
        let scale = (grow.0 + grow.1) / 2.0;
        let center = ((c[0].x + c[2].x) / 2.0 * grow.0, (c[0].y + c[2].y) / 2.0 * grow.1);
        out.push(Line { center, along, down, width: width * scale, height: height * scale, upright });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_follow_tilted_lines() {
        let (w, h) = (200, 100);
        let slope = 0.05;
        let mut map = vec![0.0; w * h];
        for x in 20..180 {
            for y in 0..6 {
                map[(40 + y + (x as f32 * slope) as usize) * w + x] = 0.9;
            }
        }
        let found = boxes(&map, w, h, (2.0, 2.0));
        assert_eq!(found.len(), 1);
        let l = found[0];
        assert!(!l.upright && (tilt(&found) - slope).abs() < 0.01, "{l:?}");
        assert!((l.center.0 - 200.0).abs() < 4.0 && (l.center.1 - 96.0).abs() < 5.0, "{l:?}");
    }

    #[test]
    fn english_letters_are_complete() {
        assert_eq!(ENGLISH_LETTERS.trim_end_matches('\n').split('\n').count(), 436);
    }
}
