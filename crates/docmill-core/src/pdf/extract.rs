//! Reads one page into positioned characters and ruling lines.

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::content::TypedIter;
use hayro_interpret::hayro_syntax::object::{Array, Dict, Name, Rect as PdfRect, String as PdfString};
use hayro_interpret::hayro_syntax::{Pdf, object::Number};
use hayro_interpret::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use hayro_interpret::*;
use std::collections::HashMap;

/// Tag that carries the active font name through the interpreter.
const FONT_TAG: &[u8] = b"DocmillFont.";
const MAX_CHARS: usize = 400_000;
const MAX_RULES: usize = 20_000;
const MAX_DOTS: usize = 2_000;

/// A character with its box. The origin is the top left corner and `y` is the baseline.
#[derive(Debug, Clone, Copy)]
pub struct Char {
    pub c: char,
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    /// Index into [`RawPage::links`] plus one; 0 means no link.
    pub link: u16,
}

/// A horizontal or vertical line: `at` is its fixed coordinate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rule {
    pub at: f32,
    pub from: f32,
    pub to: f32,
}

#[derive(Debug, Default)]
pub struct RawPage {
    pub width: f32,
    pub height: f32,
    pub chars: Vec<Char>,
    /// Text that runs in another direction than the rest of the page, already turned upright.
    pub sideways: Vec<Vec<Char>>,
    pub h_rules: Vec<Rule>,
    pub v_rules: Vec<Rule>,
    /// Heights of lines that were drawn as lines, not as the edge of a shaded box.
    pub drawn: Vec<f32>,
    pub links: Vec<String>,
    pub scanned: bool,
    /// The text was read from an image.
    pub ocr: bool,
    /// Glyphs whose characters the file does not reveal.
    pub unknown: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct FontStyle {
    bold: bool,
    italic: bool,
    mono: bool,
}

impl FontStyle {
    fn from_name(name: &str) -> Self {
        let n = name.split_once('+').map_or(name, |(_, n)| n).to_ascii_lowercase();
        let has = |list: &[&str]| list.iter().any(|w| n.contains(w));
        Self {
            bold: has(&["bold", "black", "heavy", "semibold", "demi", "cmbx", "sfbx", "sfsx", "cmssbx"])
                || n.ends_with("-medi")
                || n.contains("-medi-"),
            italic: has(&["italic", "oblique", "cmti", "sfti", "cmsl", "sfsl", "ital"]) && !n.starts_with("cmmi"),
            mono: has(&[
                "mono",
                "courier",
                "consolas",
                "menlo",
                "cmtt",
                "sftt",
                "typewriter",
                "lucidaconsole",
                "nimbusmonl",
                "sourcecode",
                "firacode",
                "inconsolata",
            ]),
        }
    }

    fn from_dict(font: &Dict) -> Self {
        let name = font.get::<Name>(b"BaseFont").map(|n| String::from_utf8_lossy(&n).into_owned()).unwrap_or_default();
        let mut s = Self::from_name(&name);
        let descendant = font.get::<Array>(b"DescendantFonts").and_then(|a| a.iter::<Dict>().next());
        let descriptor = font.get::<Dict>(b"FontDescriptor").or_else(|| descendant?.get::<Dict>(b"FontDescriptor"));
        if let Some(d) = descriptor {
            let flags = d.get::<i32>(b"Flags").unwrap_or(0);
            s.mono |= flags & 1 != 0;
            // Math fonts are slanted by design, which is not emphasis.
            s.italic |= flags & (1 << 6) != 0 && !name.contains("CMMI") && !name.contains("CMSY") && !name.contains("Math");
            s.bold |= flags & (1 << 18) != 0 || d.get::<Number>(b"FontWeight").is_some_and(|w| w.as_f64() >= 600.0);
        }
        s
    }
}

pub fn page<'a>(pdf: &'a Pdf, index: usize, cache: &InterpreterCache<'a>) -> RawPage {
    let page = &pdf.pages()[index];
    let (width, height) = page.render_dimensions();
    let base = page.initial_transform(true).to_kurbo();
    let fonts = page
        .resources()
        .fonts
        .keys()
        .filter_map(|k| {
            let dict = page.resources().fonts.get::<Dict>(&*k)?;
            Some((k.to_vec(), FontStyle::from_dict(&dict)))
        })
        .collect();
    let mut reader = Reader {
        width,
        height,
        fonts,
        by_data: HashMap::new(),
        font: None,
        chars: Vec::new(),
        h_rules: Vec::new(),
        v_rules: Vec::new(),
        dots: Vec::new(),
        boxes: Vec::new(),
        image_area: 0.0,
        unknown: 0,
    };
    let bounds = Rect::new(0.0, 0.0, width as f64, height as f64);
    let context = |render_content| {
        let settings = InterpreterSettings { render_content, ..InterpreterSettings::default() };
        Context::new(base, bounds, cache, pdf.xref(), settings)
    };
    if let Some(stream) = page.page_stream() {
        let tagged = tag_fonts(stream);
        interpret(TypedIter::new(&tagged), page.resources(), &mut context(RenderContent::PAGE), &mut reader);
    }
    let annotations: Vec<Dict> = page.raw().get::<Array>(b"Annots").map(|a| a.filter_iter::<Dict>().take(10_000).collect()).unwrap_or_default();
    // Form fields and text notes draw their own text.
    if annotations.iter().any(|a| a.contains_key(b"AP")) {
        reader.font = None;
        interpret_page(page, &mut context(RenderContent::ANNOTATIONS), &mut reader);
    }
    let links = annotations
        .iter()
        .filter(|a| a.get::<Name>(b"Subtype").is_some_and(|s| &*s == b"Link"))
        .filter_map(|a| {
            let uri = a.get::<Dict>(b"A")?.get::<PdfString>(b"URI")?;
            let url = crate::render::safe_link(&super::pdf_string(uri.as_bytes()))?;
            let r = a.get::<PdfRect>(b"Rect")?;
            let r = base.transform_rect_bbox(Rect::new(r.x0, r.y0, r.x1, r.y1));
            Some((r, url))
        })
        .take(u16::MAX as usize - 1)
        .collect();
    reader.finish(links)
}

/// Adds an empty marked section after every font change, naming the font, because the
/// interpreter does not say which font it draws with.
fn tag_fonts(src: &[u8]) -> Vec<u8> {
    let space = |b: u8| matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0 | 12);
    let mut out = Vec::with_capacity(src.len() + src.len() / 4);
    let mut last: Vec<u8> = Vec::new();
    let mut copied = 0;
    let mut i = 1;
    while i + 1 < src.len() {
        let op = &src[i..i + 2];
        let is_op = (op == b"Tf" || op == b"Do")
            && (space(src[i - 1]) || (op == b"Tf" && src[i - 1].is_ascii_digit()))
            && src.get(i + 2).is_none_or(|b| space(*b) || matches!(b, b'(' | b'[' | b'/' | b'<'));
        if !is_op {
            i += 1;
            continue;
        }
        let back = |mut p: usize, test: &dyn Fn(u8) -> bool| {
            while p > 0 && test(src[p - 1]) {
                p -= 1;
            }
            p
        };
        let end = back(i, &space);
        let name_end = if op == b"Tf" { back(back(end, &|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+')), &space) } else { end };
        let start = back(name_end, &|b| !space(b) && !matches!(b, b'/' | b'(' | b')' | b'[' | b']' | b'<' | b'>'));
        if start == 0 || src[start - 1] != b'/' || start == name_end {
            i += 2;
            continue;
        }
        out.extend_from_slice(&src[copied..i + 2]);
        copied = i + 2;
        let tag = |out: &mut Vec<u8>, name: &[u8]| {
            out.extend_from_slice(b" /");
            out.extend_from_slice(FONT_TAG);
            out.extend_from_slice(name);
            out.extend_from_slice(b" BMC EMC ");
        };
        if op == b"Tf" {
            last = src[start..name_end].to_vec();
            tag(&mut out, &last);
        } else {
            // Fonts inside an embedded form are unknown, so clear the name while it draws.
            let at = out.len() - (i + 2 - (start - 1));
            let call = out.split_off(at);
            tag(&mut out, b"");
            out.extend_from_slice(&call);
            tag(&mut out, &last);
        }
        i += 2;
    }
    out.extend_from_slice(&src[copied..]);
    out
}

#[derive(Clone, Copy)]
struct RawChar {
    ch: Char,
    /// Quarter turns of the writing direction, or 4 for slanted text.
    turn: u8,
    visible: bool,
}

struct Reader {
    width: f32,
    height: f32,
    fonts: HashMap<Vec<u8>, FontStyle>,
    by_data: HashMap<String, FontStyle>,
    font: Option<FontStyle>,
    chars: Vec<RawChar>,
    h_rules: Vec<Rule>,
    v_rules: Vec<Rule>,
    /// Small round or square shapes, which may be list bullets.
    dots: Vec<Rect>,
    /// Shaded boxes with their colour.
    boxes: Vec<(Rect, [u8; 4])>,
    image_area: f64,
    unknown: usize,
}

impl Reader {
    fn style(&mut self, glyph: &Glyph) -> FontStyle {
        if let Some(f) = self.font {
            return f;
        }
        let Glyph::Outline(o) = glyph else { return FontStyle::default() };
        let Some(data) = o.font_data() else { return FontStyle::default() };
        let name = data.postscript_name.clone().unwrap_or_default();
        *self.by_data.entry(name).or_insert_with_key(|name| {
            let s = FontStyle::from_name(name);
            FontStyle { bold: s.bold || data.weight.is_some_and(|w| w >= 600), italic: s.italic || data.is_italic, mono: s.mono || data.is_monospace }
        })
    }

    fn add(&mut self, c: char, a: Point, b: Point, up: Point, style: FontStyle, visible: bool) {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let (ux, uy) = (up.x - a.x, up.y - a.y);
        let size = ux.hypot(uy);
        if !size.is_finite() || !(0.5..=2000.0).contains(&size) || self.chars.len() >= MAX_CHARS {
            return;
        }
        // The direction comes from the glyph's up vector, which exists even for zero-width glyphs.
        let turn = if uy.abs() > 8.0 * ux.abs() {
            if uy < 0.0 { 0 } else { 2 }
        } else if ux.abs() > 8.0 * uy.abs() {
            if ux < 0.0 { 1 } else { 3 }
        } else if uy < 0.0 && ux.abs() < 0.4 * uy.abs() && dy.abs() <= 0.02 * dx.abs() {
            0 // Slanted letters on a straight line.
        } else {
            4
        };
        let (w, h) = (self.width as f64, self.height as f64);
        let place = |p: Point| match turn {
            1 => (h - p.y, p.x),
            2 => (w - p.x, h - p.y),
            3 => (p.y, w - p.x),
            _ => (p.x, p.y),
        };
        let (pa, pb) = (place(a), place(b));
        let inside = a.x > -2.0 && a.y > -2.0 && a.x < w + 2.0 && a.y < h + size;
        if !inside {
            return;
        }
        let ch = Char {
            c,
            x0: pa.0.min(pb.0) as f32,
            x1: pa.0.max(pb.0) as f32,
            y: pa.1 as f32,
            size: size as f32,
            bold: style.bold,
            italic: style.italic,
            mono: style.mono,
            link: 0,
        };
        self.chars.push(RawChar { ch, turn, visible });
    }

    fn rule(&mut self, horizontal: bool, at: f64, from: f64, to: f64) {
        let list = if horizontal { &mut self.h_rules } else { &mut self.v_rules };
        let (from, to) = (from.min(to) as f32, from.max(to) as f32);
        if list.len() < MAX_RULES && to - from >= 4.0 && at.is_finite() {
            list.push(Rule { at: at as f32, from, to });
        }
    }

    fn segment(&mut self, a: Point, b: Point) {
        if (a.y - b.y).abs() <= 0.7 {
            self.rule(true, (a.y + b.y) / 2.0, a.x, b.x);
        } else if (a.x - b.x).abs() <= 0.7 {
            self.rule(false, (a.x + b.x) / 2.0, a.y, b.y);
        }
    }

    fn filled(&mut self, r: Rect, color: Option<[u8; 4]>) {
        let (w, h) = (r.width(), r.height());
        if h <= 3.0 && w > h {
            self.rule(true, r.center().y, r.x0, r.x1);
        } else if w <= 3.0 {
            self.rule(false, r.center().x, r.y0, r.y1);
        } else if h < self.height as f64 * 0.3 {
            let color = color.unwrap_or([0, 0, 0, 255]);
            // White boxes cannot be seen on a white page.
            if color[..3] != [255; 3] && self.boxes.len() < MAX_RULES / 4 {
                self.boxes.push((r, color));
            }
        }
    }

    /// The edges of shaded cells work like lines, unless they lie inside a box of the same colour.
    fn add_box_edges(&mut self) {
        let boxes = std::mem::take(&mut self.boxes);
        let hidden = |i: usize| {
            let (r, color) = boxes[i];
            boxes.iter().enumerate().any(|(j, (b, c))| {
                let around = b.x0 <= r.x0 + 1.5 && b.y0 <= r.y0 + 1.5 && b.x1 >= r.x1 - 1.5 && b.y1 >= r.y1 - 1.5;
                j != i && *c == color && around && (b.area() > r.area() + 1.0 || j < i)
            })
        };
        let all = boxes.len() > 3000;
        for (r, _) in (0..boxes.len()).filter(|&i| all || !hidden(i)).map(|i| boxes[i]) {
            self.rule(true, r.y0, r.x0, r.x1);
            self.rule(true, r.y1, r.x0, r.x1);
            self.rule(false, r.x0, r.y0, r.y1);
            self.rule(false, r.x1, r.y0, r.y1);
        }
    }

    fn finish(mut self, links: Vec<(Rect, String)>) -> RawPage {
        let drawn = self.h_rules.iter().map(|r| r.at).collect();
        self.add_box_edges();
        let shown = self.chars.iter().filter(|c| c.visible && !c.ch.c.is_whitespace()).count();
        let hidden = self.chars.iter().filter(|c| !c.visible).count();
        let page_area = (self.width * self.height).max(1.0) as f64;
        // A scan with recognised text has a full invisible text layer.
        let use_hidden = hidden > 20 && shown * 10 < hidden;
        let scanned = shown + hidden < 10 && self.unknown < 10 && self.image_area > page_area * 0.3;
        let mut by_turn: [Vec<Char>; 4] = Default::default();
        for mut c in self.chars {
            if c.turn > 3 || !(c.visible || use_hidden) {
                continue;
            }
            if c.turn == 0 {
                let mid = Point::new((c.ch.x0 + c.ch.x1) as f64 / 2.0, (c.ch.y - c.ch.size * 0.3) as f64);
                if let Some(i) = links.iter().position(|l| l.0.contains(mid)) {
                    c.ch.link = i as u16 + 1;
                }
            }
            by_turn[c.turn as usize].push(c.ch);
        }
        // A page with thousands of dots is a chart.
        if self.dots.len() <= MAX_DOTS {
            add_bullets(&mut by_turn[0], &self.dots);
        }
        let main = (0..4).rev().max_by_key(|t| by_turn[*t].len()).unwrap_or(0);
        let (w, h) = (self.width, self.height);
        // Lines have to turn together with the text.
        let turn_rules = |rules: Vec<Rule>, size: f32, flip_at: bool, flip_span: bool| -> Vec<Rule> {
            rules
                .into_iter()
                .map(|r| Rule {
                    at: if flip_at { size - r.at } else { r.at },
                    from: if flip_span { size - r.to } else { r.from },
                    to: if flip_span { size - r.from } else { r.to },
                })
                .collect()
        };
        let (hr, vr) = (self.h_rules, self.v_rules);
        let (h_rules, v_rules) = match main {
            // x' = h - y, y' = x
            1 => (turn_rules(vr, h, false, true), turn_rules(hr, h, true, false)),
            // x' = y, y' = w - x
            3 => (turn_rules(vr, w, true, false), turn_rules(hr, w, false, true)),
            2 => {
                let hs = hr.into_iter().map(|r| Rule { at: h - r.at, from: w - r.to, to: w - r.from }).collect();
                let vs = vr.into_iter().map(|r| Rule { at: w - r.at, from: h - r.to, to: h - r.from }).collect();
                (hs, vs)
            }
            _ => (hr, vr),
        };
        let chars = std::mem::take(&mut by_turn[main]);
        let (width, height) = if main % 2 == 1 { (h, w) } else { (w, h) };
        RawPage {
            width,
            height,
            chars,
            sideways: by_turn.into_iter().filter(|c| !c.is_empty()).collect(),
            h_rules,
            v_rules,
            drawn,
            links: links.into_iter().map(|l| l.1).collect(),
            scanned,
            ocr: false,
            unknown: self.unknown,
        }
    }
}

/// Browsers draw list bullets as shapes. Turns those that sit just before a line into text.
fn add_bullets(chars: &mut Vec<Char>, dots: &[Rect]) {
    if dots.is_empty() || chars.is_empty() {
        return;
    }
    chars.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut found: Vec<Char> = Vec::new();
    for d in dots {
        let (x0, x1, mid) = (d.x0 as f32, d.x1 as f32, d.center().y as f32);
        let from = chars.partition_point(|c| c.y < mid);
        let near = chars[from..].iter().take_while(|c| c.y < mid + 40.0);
        // The dot has to be at the height of small letters, not on the baseline or above the text.
        let row = || near.clone().filter(|c| c.c != ' ' && (0.12..0.6).contains(&((c.y - mid) / c.size)) && x1 - x0 < c.size * 0.75);
        let Some(next) = row().filter(|c| c.x0 >= x1).min_by(|a, b| a.x0.total_cmp(&b.x0)) else { continue };
        let gap = next.x0 - x1;
        let alone = !row().any(|c| c.x0 < x1 && c.x1 > x0 - c.size * 2.0);
        let new = !found.iter().any(|f| f.y == next.y && (f.x0 - x0).abs() < 2.0);
        if alone && new && gap > next.size * 0.2 && gap < next.size * 2.0 && !super::assemble::is_bullet(next.c) {
            // The bullet reaches close to the text, so that both stay in one piece.
            let end = x1.max(next.x0 - next.size * 0.4);
            found.push(Char { c: '•', x0, x1: end, bold: false, italic: false, mono: false, link: 0, ..*next });
        }
    }
    chars.extend(found);
}

impl<'a> Device<'a> for Reader {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) || self.h_rules.len() + self.v_rules.len() >= MAX_RULES {
            return;
        }
        let color = match &props.paint {
            Paint::Color(c) => Some(c.to_rgba().to_rgba8()),
            Paint::Pattern(_) => None,
        };
        if color.is_some_and(|c| c[3] == 0) {
            return;
        }
        let b = props.transform.transform_rect_bbox(path.bounding_box());
        let (w, h) = (b.width(), b.height());
        if (1.5..=9.0).contains(&w) && (w - h).abs() < w * 0.15 && self.dots.len() <= MAX_DOTS {
            self.dots.push(b);
        }
        let stroke = matches!(mode, DrawMode::Stroke(_) | DrawMode::FillAndStroke(..));
        let mut start = Point::ZERO;
        let mut last = Point::ZERO;
        // Curved shapes and slanted edges are not table lines, but thin lines may have slanted ends.
        let mut straight = true;
        let mut curved = false;
        let mut bounds: Option<Rect> = None;
        let done = |r: Option<Rect>, straight: bool, curved: bool, this: &mut Self| {
            let Some(r) = r.filter(|_| !stroke && !curved) else { return };
            if straight || r.width().min(r.height()) <= 3.0 {
                this.filled(r, color);
            }
        };
        for el in path.elements() {
            let to = match el {
                PathEl::MoveTo(p) => {
                    done(bounds.take(), straight, curved, self);
                    curved = false;
                    start = props.transform * *p;
                    last = start;
                    straight = true;
                    bounds = Some(Rect::from_points(start, start));
                    continue;
                }
                PathEl::LineTo(p) => props.transform * *p,
                PathEl::ClosePath => start,
                PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
                    curved = true;
                    last = props.transform * *p;
                    continue;
                }
            };
            if stroke {
                self.segment(last, to);
            }
            // Only boxes aligned with the page can be table lines.
            straight &= (last.x - to.x).abs() < 0.7 || (last.y - to.y).abs() < 0.7;
            bounds = bounds.map(|b| b.union_pt(to));
            last = to;
        }
        done(bounds, straight, curved, self);
    }

    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let visible = !matches!(mode, DrawMode::Invisible);
        let Some(first) = run.glyphs().first() else { return };
        let style = self.style(first);
        for g in run.glyphs() {
            let t: Affine = props.transform * g.transform();
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            };
            let a = t * Point::ZERO;
            let b = t * Point::new(advance.unwrap_or(500.0) as f64, 0.0);
            let up = t * Point::new(0.0, 1000.0);
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => expand(c).map_or_else(|| c.to_string(), str::to_string),
                Some(BfString::String(s)) => s,
                None => {
                    self.unknown += 1;
                    continue;
                }
            };
            // One glyph can stand for several letters, such as the "fi" ligature.
            let n = text.chars().count().max(1) as f64;
            for (i, c) in text.chars().enumerate() {
                let c = match c {
                    '\u{f0b7}' | '\u{f0a8}' | '\u{25cf}' => '•',
                    '\u{f0a7}' => '▪',
                    '\u{f0d8}' => '➢',
                    '\u{f0fc}' => '✓',
                    '\u{a0}' | '\t' | '\n' | '\r' => ' ',
                    c if c.is_control() || matches!(c, '\u{fffd}' | '\u{200b}' | '\u{feff}') => continue,
                    c => c,
                };
                self.add(c, a.lerp(b, i as f64 / n), a.lerp(b, (i + 1) as f64 / n), up + (a.lerp(b, i as f64 / n) - a), style, visible);
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let r = Rect::new(0.0, 0.0, image.width() as f64, image.height() as f64);
        let shown = props.transform.transform_rect_bbox(r).intersect(Rect::new(0.0, 0.0, self.width as f64, self.height as f64));
        self.image_area += shown.area().max(0.0);
    }

    fn begin_marked_content(&mut self, tag: &[u8], _: Option<&Dict<'_>>) {
        if let Some(name) = tag.strip_prefix(FONT_TAG) {
            self.font = self.fonts.get(name).copied();
        }
    }
}

fn expand(c: char) -> Option<&'static str> {
    Some(match c {
        'ﬀ' => "ff",
        'ﬁ' => "fi",
        'ﬂ' => "fl",
        'ﬃ' => "ffi",
        'ﬄ' => "ffl",
        'ﬅ' | 'ﬆ' => "st",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_are_tagged_without_changing_the_rest() {
        let got = tag_fonts(b"BT /F1 12 Tf (a) Tj ET /Im0 Do BT (b) Tj /F2 9.5 Tf ET");
        let got = String::from_utf8(got).unwrap();
        assert!(got.contains("/F1 12 Tf /DocmillFont.F1 BMC EMC "), "{got}");
        assert!(got.contains("/DocmillFont. BMC EMC /Im0 Do /DocmillFont.F1 BMC EMC "), "{got}");
        assert!(got.contains("/F2 9.5 Tf /DocmillFont.F2 BMC EMC "), "{got}");
    }

    #[test]
    fn style_from_font_names() {
        assert!(FontStyle::from_name("ABCDEF+CMBX12").bold);
        assert!(FontStyle::from_name("NimbusRomNo9L-Medi").bold);
        assert!(!FontStyle::from_name("Montserrat-Medium").bold);
        assert!(FontStyle::from_name("Arial-BoldItalicMT").italic);
        assert!(!FontStyle::from_name("CMMI10").italic);
        assert!(FontStyle::from_name("DejaVuSansMono").mono);
    }
}
